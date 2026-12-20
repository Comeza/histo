//! Reading and splitting stdin.

use std::io::{self, BufRead};

pub struct Input {
    /// Non-empty items, one per line (or one field per line with `--field`).
    pub values: Vec<String>,
    /// Lines that did not have the requested field.
    pub missing_field: usize,
}

/// Extract the 1-based `n`th field of `line`, splitting on `delim`
/// or on runs of whitespace when no delimiter is given.
fn extract(line: &str, n: usize, delim: Option<char>) -> Option<&str> {
    let idx = n.checked_sub(1)?;
    let field = match delim {
        Some(d) => line.split(d).nth(idx),
        None => line.split_whitespace().nth(idx),
    };
    field.map(str::trim)
}

/// Read all lines. Invalid UTF-8 is replaced rather than rejected, and blank
/// lines are ignored.
pub fn read_items<R: BufRead>(
    mut reader: R,
    field: Option<usize>,
    delim: Option<char>,
) -> io::Result<Input> {
    let mut values = Vec::new();
    let mut missing_field = 0;
    let mut buf = Vec::new();

    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        let item = match field {
            None => Some(line),
            Some(n) => extract(line, n, delim),
        };
        match item {
            Some(s) if !s.is_empty() => values.push(s.to_string()),
            _ => missing_field += 1,
        }
    }

    Ok(Input {
        values,
        missing_field,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str, field: Option<usize>, delim: Option<char>) -> Input {
        read_items(s.as_bytes(), field, delim).unwrap()
    }

    #[test]
    fn skips_blank_lines_and_trims() {
        let i = read("  a \n\n\r\nb\r\n", None, None);
        assert_eq!(i.values, vec!["a", "b"]);
        assert_eq!(i.missing_field, 0);
    }

    #[test]
    fn extracts_csv_field() {
        let i = read("x,1,foo\ny, 2 ,bar\nz\n", Some(2), Some(','));
        assert_eq!(i.values, vec!["1", "2"]);
        assert_eq!(i.missing_field, 1);
    }

    #[test]
    fn extracts_whitespace_field() {
        let i = read("a   b  c\nd e\n", Some(3), None);
        assert_eq!(i.values, vec!["c"]);
        assert_eq!(i.missing_field, 1);
    }

    #[test]
    fn tolerates_invalid_utf8() {
        let i = read_items(&b"ok\n\xff\xfe\n"[..], None, None).unwrap();
        assert_eq!(i.values.len(), 2);
    }
}
