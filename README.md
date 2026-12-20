# histo

Draw a histogram in the terminal from lines on stdin.

- **Numbers** are sorted into buckets (equal width, fixed width, or your own edges).
- **Text** is counted and clustered (exact, case-insensitive, or fuzzy).
- **Dates** are grouped by day, week, month or year and drawn as a heatmap.

## Usage

```sh
histo [OPTIONS] < input
```

### Examples

```sh
seq 1 1000 | histo                         # automatic buckets
cat latencies.txt | histo -e 0,10,100,1000 # your own buckets
cut -d, -f3 data.csv | histo -w 0.5        # 0.5-wide buckets
histo -f 2 -d, -m numeric < data.csv       # column 2 of a CSV, skipping the header
cat access.log | histo -f 9                # distribution of HTTP status codes
cat errors.log | histo -i -t 10            # ten most common messages
cat names.txt | histo --fuzzy 0.85         # merge typos and near-duplicates
cat essay.txt | histo --words -i -t 15     # most common words
cat data.txt | histo --format json | jq .  # machine-readable
git log --format=%as | histo               # commits per day, as a calendar
histo -f4 < access.log                     # requests per day (field 4 is "[10/Oct/2026:13:55:36")
histo --by month < events.txt              # one row per year, one column per month
histo --epoch --by week < times.txt        # Unix timestamps
histo --date-format '%m/%d/%Y' < us.txt    # a format that can't be detected
```

## Notes

- Buckets are half-open `[lo, hi)`, except the last, which also includes its upper edge.
- Bucket labels are rounded for display. `--format json` has the exact `lo`/`hi` of each bucket.
- Fuzzy clustering: distinct lines are visited from most to least frequent. Each joins the most
  similar existing cluster if `1 - edit_distance / longer_length` reaches the threshold, otherwise
  it starts a new cluster. Comparison is against each cluster's first (most frequent) member, so
  clusters can't chain together through intermediate spellings. Cost grows with
  (distinct lines × clusters), which is fine for tens of thousands of distinct values.
- Each cluster is labelled with its most common spelling; `(+N)` is the number of other spellings
  merged into it.
- Date heatmaps need about 60 columns for a full year of days; narrower terminals overflow rather
  than wrap. With more than 60 rows (week, month, year), only years that have data are shown.
- Week labels in `--view bars` and in the "busiest" line are the first day of the week.
- Exit codes: `0` success, `1` empty input, `2` bad options or no usable numbers.
