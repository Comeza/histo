mod date;
mod heat;
mod input;
mod model;
mod numeric;
mod render;
mod text;

use std::default;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{bail, Result};
use clap::builder::Str;
use clap::{CommandFactory, Parser, ValueEnum};

use clap_complete::{Generator, Shell};
use date::{DateData, DateParser, Period, View, WeekStart};
use model::{Histogram, Kind};
use numeric::NumericOpts;
use render::RenderOpts;
use text::{SortOrder, TextOpts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// Numeric if every line is a number, date if every line is a date, otherwise text
    Auto,
    /// Bucket numbers; lines that are not numbers are skipped
    Numeric,
    /// Count and cluster lines as text
    Text,
    /// Group dates by day, week, month or year; lines that are not dates are skipped
    Date,
}

/// What `run` ends up drawing.
enum Built {
    Hist(Histogram),
    Heat { data: DateData, period: Period },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Bars,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ColorWhen {
    Auto,
    Always,
    Never,
}

/// Draw a histogram in the terminal from lines on stdin.
///
/// Numbers are sorted into buckets, text is counted and clustered, and
/// dates are grouped by day, week, month or year and shown as a heatmap.
#[derive(Parser, Debug)]
#[command(
    name = "histo",
    version,
    after_help = "\
Examples:
  seq 1 1000 | histo                        numbers, automatic buckets
  cat latencies.txt | histo -b 20           20 equal-width buckets
  cat sizes.txt | histo -e 0,10,100,1000    custom bucket edges
  cut -d, -f3 data.csv | histo -w 0.5       buckets 0.5 wide
  histo -f 3 -d, < data.csv                 use column 3 of a CSV file
  cat errors.log | histo -i -t 10           top 10 lines, ignoring case
  cat names.txt | histo --fuzzy 0.8         merge near-duplicates
  cat essay.txt | histo --words -t 15       top 15 words
  git log --format=%as | histo              commits per day, as a calendar
  histo --by month < events.txt             events per month, one row per year
  histo --epoch --by week < times.txt       Unix timestamps, per week
  histo --by month --view bars < dates.txt  one bar per month"
)]
struct Cli {
    /// How to interpret the input
    #[arg(short, long, value_enum, default_value_t = Mode::Auto)]
    mode: Mode,

    /// Use field N (1-based) of each line
    #[arg(short, long, value_name = "N", help_heading = "Input")]
    field: Option<usize>,

    /// Field delimiter for --field (default: any whitespace)
    #[arg(short, long, value_name = "CHAR", help_heading = "Input")]
    delimiter: Option<char>,

    /// Number of equal-width buckets (default: Sturges' rule)
    #[arg(
        short,
        long,
        value_name = "N",
        conflicts_with_all = ["bin_width", "edges"],
        help_heading = "Numeric buckets"
    )]
    buckets: Option<usize>,

    /// Width of each bucket, starting at the minimum
    #[arg(
        short = 'w',
        long,
        value_name = "W",
        allow_hyphen_values = true,
        conflicts_with = "edges",
        help_heading = "Numeric buckets"
    )]
    bin_width: Option<f64>,

    /// Explicit comma-separated bucket edges, e.g. 0,10,100,1000
    #[arg(
        short,
        long,
        value_name = "E1,E2,...",
        value_delimiter = ',',
        allow_hyphen_values = true,
        conflicts_with_all = ["min", "max"],
        help_heading = "Numeric buckets"
    )]
    edges: Option<Vec<f64>>,

    /// Lower end of the bucket range (smaller values get their own row)
    #[arg(
        long,
        value_name = "X",
        allow_hyphen_values = true,
        help_heading = "Numeric buckets"
    )]
    min: Option<f64>,

    /// Upper end of the bucket range (larger values get their own row)
    #[arg(
        long,
        value_name = "X",
        allow_hyphen_values = true,
        help_heading = "Numeric buckets"
    )]
    max: Option<f64>,

    /// Treat lines that differ only in case as the same
    #[arg(short, long, help_heading = "Text clusters")]
    ignore_case: bool,

    /// Merge similar lines: similarity threshold in (0, 1], e.g. 0.8
    #[arg(
        long,
        value_name = "T",
        value_parser = parse_threshold,
        help_heading = "Text clusters"
    )]
    fuzzy: Option<f64>,

    /// Count words instead of whole lines
    #[arg(long, help_heading = "Text clusters")]
    words: bool,

    /// Show only the N biggest clusters; the rest become one "other" row
    #[arg(short, long, value_name = "N", help_heading = "Text clusters")]
    top: Option<usize>,

    /// Order of the rows (default: count)
    #[arg(short, long, value_enum, help_heading = "Text clusters")]
    sort: Option<SortOrder>,

    /// Group dates by this period (default: day up to ~3 years, then month, then year)
    #[arg(long, value_enum, help_heading = "Dates")]
    by: Option<Period>,

    /// Show dates as a heatmap or as one bar per period (default: heatmap)
    #[arg(long, value_enum, help_heading = "Dates")]
    view: Option<View>,

    /// First day of the week (default: mon)
    #[arg(long, value_enum, help_heading = "Dates")]
    week_start: Option<WeekStart>,

    /// Date format as strftime, e.g. "%d-%m-%Y %H:%M" (default: detect common formats)
    #[arg(
        long,
        value_name = "FMT",
        conflicts_with = "epoch",
        help_heading = "Dates"
    )]
    date_format: Option<String>,

    /// Read numbers as Unix timestamps in UTC (seconds, or milliseconds if very large)
    #[arg(long, help_heading = "Dates")]
    epoch: bool,

    /// Output format
    #[arg(long, value_enum, default_value_t = Format::Bars, help_heading = "Output")]
    format: Format,

    /// Total output width (default: terminal width, or 80)
    #[arg(long, value_name = "COLS", help_heading = "Output")]
    width: Option<usize>,

    /// When to color the bars
    #[arg(long, value_enum, default_value_t = ColorWhen::Auto, help_heading = "Output")]
    color: ColorWhen,

    /// Generate autocompletions.
    #[arg(long, value_enum, help_heading = "Other", value_name = "Shell")]
    generate: Option<Shell>,
}

fn parse_threshold(s: &str) -> Result<f64, String> {
    let t: f64 = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
    if t > 0.0 && t <= 1.0 {
        Ok(t)
    } else {
        Err("must be greater than 0 and at most 1".to_string())
    }
}

impl Cli {
    /// Reject options that make no sense for the input kind that was found.
    fn check_options(&self, kind: Kind) -> Result<()> {
        let numeric_used = self.buckets.is_some()
            || self.bin_width.is_some()
            || self.edges.is_some()
            || self.min.is_some()
            || self.max.is_some();
        let text_used = self.ignore_case
            || self.fuzzy.is_some()
            || self.words
            || self.top.is_some()
            || self.sort.is_some();
        let date_used = self.by.is_some()
            || self.view.is_some()
            || self.week_start.is_some()
            || self.date_format.is_some()
            || self.epoch;
        let numeric_msg = "--buckets/--bin-width/--edges/--min/--max only apply to numeric input \
                           (use --mode numeric to force it)";
        let text_msg = "--ignore-case/--fuzzy/--words/--top/--sort only apply to text input \
                        (use --mode text to force it)";
        let date_msg = "--by/--view/--week-start/--date-format/--epoch only apply to date input \
                        (use --mode date to force it)";
        match kind {
            Kind::Numeric if text_used => bail!(text_msg),
            Kind::Numeric if date_used => bail!(date_msg),
            Kind::Text if numeric_used => bail!(numeric_msg),
            Kind::Text if date_used => bail!(date_msg),
            Kind::Date if numeric_used => bail!(numeric_msg),
            Kind::Date if text_used => bail!(text_msg),
            _ => {}
        }
        if self.field == Some(0) {
            bail!("--field is 1-based");
        }
        if self.top == Some(0) {
            bail!("--top must be at least 1");
        }
        Ok(())
    }

    fn color_enabled(&self) -> bool {
        match self.color {
            ColorWhen::Always => true,
            ColorWhen::Never => false,
            ColorWhen::Auto => {
                io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            }
        }
    }

    fn width(&self) -> usize {
        self.width
            .or_else(|| terminal_size::terminal_size().map(|(w, _)| w.0 as usize))
            .unwrap_or(80)
            .max(30)
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();

    if let Some(shell) = cli.generate {
        clap_complete::generate(
            shell,
            &mut Cli::command(),
            env!("CARGO_BIN_NAME"),
            &mut std::io::stdout(),
        );

        return Ok(ExitCode::SUCCESS);
    }

    if io::stdin().is_terminal() {
        eprintln!("histo: reading from stdin, press Ctrl-D to finish");
    }
    let input = input::read_items(io::stdin().lock(), cli.field, cli.delimiter)?;
    if input.values.is_empty() {
        eprintln!("histo: no input");
        return Ok(ExitCode::from(1));
    }

    if let Some(f) = &cli.date_format {
        date::validate_format(f)?;
    }
    let parser = DateParser::new(cli.date_format.clone(), cli.epoch);
    // Giving a date option is a request for dates.
    let mode = match cli.mode {
        Mode::Auto if cli.epoch || cli.date_format.is_some() => Mode::Date,
        m => m,
    };

    let (numbers, not_numbers) = numeric::parse_all(&input.values);
    let n_lines = input.values.len();
    // In auto mode this stops at the first line that is not a date, so plain
    // text costs next to nothing; when every line is a date it is reused below.
    let strict_dates = if mode == Mode::Auto && not_numbers > 0 {
        date::parse_strict(&input.values, &parser)
    } else {
        None
    };
    let kind = match mode {
        Mode::Numeric => Kind::Numeric,
        Mode::Text => Kind::Text,
        Mode::Date => Kind::Date,
        Mode::Auto if not_numbers == 0 => Kind::Numeric,
        Mode::Auto if strict_dates.is_some() => Kind::Date,
        Mode::Auto => {
            if numbers.len() * 2 >= n_lines {
                eprintln!(
                    "histo: {not_numbers} of {n_lines} lines are not numbers, so the input is \
                     treated as text; use --mode numeric to skip them"
                );
            } else {
                // Only look at the start: this is just for the hint.
                let sample = &input.values[..n_lines.min(1000)];
                let dates = sample.iter().filter(|v| parser.parse(v).is_some()).count();
                if dates * 2 >= sample.len() {
                    eprintln!(
                        "histo: some lines are not dates, so the input is treated as text; \
                         use --mode date to skip them"
                    );
                }
            }
            Kind::Text
        }
    };
    cli.check_options(kind)?;

    let built = match kind {
        Kind::Date => {
            let (dates, not_dates) = match strict_dates {
                Some(dates) => (dates, 0),
                None => date::parse_all(&input.values, &parser),
            };
            if dates.is_empty() {
                if cli.date_format.is_some() {
                    bail!("no line matches --date-format");
                } else if numbers.len() * 2 >= n_lines && !cli.epoch {
                    bail!("no dates found in the input (for Unix timestamps, add --epoch)");
                }
                bail!("no dates found in the input");
            }
            let data = DateData::new(
                &dates,
                not_dates + input.missing_field,
                cli.week_start.unwrap_or(WeekStart::Mon),
            );
            let period = cli.by.unwrap_or_else(|| data.default_period());
            if cli.format == Format::Json || cli.view == Some(View::Bars) {
                Built::Hist(data.to_histogram(period)?)
            } else {
                Built::Heat { data, period }
            }
        }
        Kind::Numeric => {
            if numbers.is_empty() {
                bail!("no numbers found in the input");
            }
            let opts = NumericOpts {
                buckets: cli.buckets,
                bin_width: cli.bin_width,
                edges: cli.edges.clone(),
                min: cli.min,
                max: cli.max,
            };
            Built::Hist(numeric::build(
                &numbers,
                not_numbers + input.missing_field,
                &opts,
            )?)
        }
        Kind::Text => {
            let opts = TextOpts {
                ignore_case: cli.ignore_case,
                fuzzy: cli.fuzzy,
                words: cli.words,
                top: cli.top,
                sort: cli.sort.unwrap_or(SortOrder::Count),
            };
            Built::Hist(text::build(&input.values, input.missing_field, &opts))
        }
    };

    let skipped = match &built {
        Built::Hist(h) => h.skipped,
        Built::Heat { data, .. } => data.skipped,
    };
    if skipped > 0 {
        eprintln!("histo: skipped {skipped} unusable line(s)");
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let opts = RenderOpts {
        width: cli.width(),
        color: cli.color_enabled(),
    };
    match (&built, cli.format) {
        (Built::Hist(h), Format::Json) => render::render_json(h, &mut out)?,
        (Built::Hist(h), Format::Bars) => render::render(h, &opts, &mut out)?,
        (Built::Heat { data, period }, _) => heat::render_heat(data, *period, &opts, &mut out)?,
    }
    out.flush()?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            // `histo ... | head` closes the pipe early; that is not an error.
            if let Some(io_err) = e.downcast_ref::<io::Error>() {
                if io_err.kind() == io::ErrorKind::BrokenPipe {
                    return ExitCode::SUCCESS;
                }
            }
            eprintln!("histo: {e:#}");
            ExitCode::from(2)
        }
    }
}
