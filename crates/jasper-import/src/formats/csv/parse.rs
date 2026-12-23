//! CSV text parsing: the reference importer's delimiter detection and
//! line semantics (quoted commas, multi-line fields, doubled quotes,
//! trimmed fields, blank lines dropped), fed through the `csv` crate's
//! RFC 4180 record reader.
//!
//! The separator is detected from a sample of the parsed first records,
//! not by counting characters: counting would let commas inside an
//! unquoted header outvote the real `;` separator that spreadsheet apps
//! in comma-decimal locales write.

use std::collections::HashSet;

/// The separators spreadsheet apps write. The first wins a tie.
const DELIMITERS: [char; 4] = [',', ';', '\t', '|'];

/// Cells beyond the input size that rows may fill in. A short row gets an
/// empty value per missing column, so without a budget a wide header over
/// many near-empty rows (`x\n`) turned a tiny file into rows x columns
/// map entries. Full rows never hit it: each cell costs at least its
/// delimiter byte.
pub(crate) const MAX_FILLED_CELLS: usize = 4_000_000;

/// A parsed CSV document: the header names in file order, and one
/// header-value map per data row (all values strings; extra fields beyond
/// the headers are dropped, missing ones are empty).
#[derive(Debug, Default)]
pub struct ParsedCsv {
    pub headers: Vec<String>,
    pub rows: Vec<serde_json::Map<String, serde_json::Value>>,
    /// Data rows left out because the cell budget ran out.
    pub dropped_rows: usize,
}

impl ParsedCsv {
    /// Headers deduplicated in first-occurrence order. Duplicate column
    /// names share one value (the row's last write wins), so frontmatter
    /// and property lists iterate these.
    pub fn unique_headers(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for header in &self.headers {
            if seen.insert(header.clone()) {
                out.push(header.clone());
            }
        }
        out
    }

    /// Whether the document carries anything importable.
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() || self.rows.is_empty()
    }
}

/// Parse CSV text into headers plus one map per data row.
pub fn parse_csv(content: &str, has_header_row: bool) -> ParsedCsv {
    let lines = split_csv_lines(content);
    if lines.is_empty() {
        return ParsedCsv::default();
    }
    let delimiter = detect_delimiter(&lines);

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter as u8)
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());

    let mut records: Vec<Vec<String>> = Vec::new();
    for record in reader.records() {
        let Ok(record) = record else { continue };
        let fields: Vec<String> = record.iter().map(unmark_formula).collect();
        // The reference's line splitter drops blank lines entirely.
        if fields.len() == 1 && fields[0].trim().is_empty() {
            continue;
        }
        records.push(fields);
    }
    if records.is_empty() {
        return ParsedCsv::default();
    }

    let (headers, data): (Vec<String>, Vec<Vec<String>>) = if has_header_row {
        (records[0].clone(), records[1..].to_vec())
    } else {
        (
            (0..records[0].len())
                .map(|i| format!("Column {}", i + 1))
                .collect(),
            records,
        )
    };

    const MAX_HEADER_CLONE_BYTES: usize = 64 << 20;
    let budget = content.len().saturating_add(MAX_FILLED_CELLS);
    let kept = if headers.is_empty() {
        data.len()
    } else {
        let header_bytes: usize = headers.iter().map(String::len).sum();
        let byte_budget = content.len().saturating_mul(8).max(MAX_HEADER_CLONE_BYTES);
        let kept_by_bytes = byte_budget.checked_div(header_bytes).unwrap_or(data.len());
        data.len().min(budget / headers.len()).min(kept_by_bytes)
    };
    let rows = data[..kept]
        .iter()
        .map(|fields| {
            let mut row = serde_json::Map::new();
            for (j, header) in headers.iter().enumerate() {
                let value = fields.get(j).map(String::as_str).unwrap_or("");
                row.insert(header.clone(), serde_json::Value::String(value.to_string()));
            }
            row
        })
        .collect();

    ParsedCsv {
        headers,
        rows,
        dropped_rows: data.len() - kept,
    }
}

/// Take off the `'` a CSV export puts before a cell that a spreadsheet would
/// run as a formula. The mirror of `neutralize_formula` in `jasper-export`: a
/// `'` before anything else, a plain number included, is part of the text.
fn unmark_formula(cell: &str) -> String {
    let Some(rest) = cell.strip_prefix('\'') else {
        return cell.to_string();
    };
    let text = rest.trim_start_matches('\'');
    let number = text.strip_prefix(['+', '-']).is_some_and(|n| {
        let (int, frac) = n.split_once('.').unwrap_or((n, "0"));
        [int, frac]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    });
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) && !number {
        rest.trim().to_string()
    } else {
        cell.to_string()
    }
}

/// Split raw CSV text into physical lines, keeping quoted newlines inside
/// a field on one line and dropping blank lines.
pub fn split_csv_lines(content: &str) -> Vec<String> {
    fn flush(lines: &mut Vec<String>, current: &mut String) {
        if !current.trim().is_empty() {
            lines.push(std::mem::take(current));
        } else {
            current.clear();
        }
    }

    let mut lines = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = content.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                current.push('"');
                if in_quotes && chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            '\n' if !in_quotes => flush(&mut lines, &mut current),
            '\r' if !in_quotes => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                flush(&mut lines, &mut current);
            }
            other => current.push(other),
        }
    }
    flush(&mut lines, &mut current);
    lines
}

/// Split one physical line into its field values. A quote opens a quoted
/// field only at the start of the field; `""` inside quotes is one quote;
/// every value is trimmed at the end.
pub fn parse_csv_line(line: &str, delimiter: char) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut start_of_field = true;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '"' && start_of_field {
            in_quotes = true;
            start_of_field = false;
        } else if c == '"' && in_quotes {
            if next == Some('"') {
                current.push('"');
                i += 1;
            } else {
                in_quotes = false;
            }
        } else if c == delimiter && !in_quotes {
            values.push(std::mem::take(&mut current));
            start_of_field = true;
        } else {
            if c != ' ' || !start_of_field || !current.is_empty() {
                current.push(c);
                start_of_field = false;
            }
        }
        i += 1;
    }
    values.push(current);
    values.into_iter().map(|v| v.trim().to_string()).collect()
}

/// The separator that splits the most of the first 100 records into as
/// many columns as the header, or a comma when none gives two columns.
fn detect_delimiter(lines: &[String]) -> char {
    let sample = if lines.len() > 100 {
        &lines[..100]
    } else {
        lines
    };
    let mut best = ',';
    let mut best_score = 0usize;
    for delimiter in DELIMITERS {
        let width = parse_csv_line(&sample[0], delimiter).len();
        if width < 2 {
            continue;
        }
        let score = sample
            .iter()
            .filter(|line| parse_csv_line(line, delimiter).len() == width)
            .count();
        if score > best_score {
            best = delimiter;
            best_score = score;
        }
    }
    best
}

#[cfg(all(test, feature = "csv"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn row_fields(line: &str, delimiter: char) -> Vec<String> {
        parse_csv_line(line, delimiter)
    }

    #[test]
    fn keeps_a_comma_that_is_inside_quotes() {
        assert_eq!(row_fields("a,\"b,c\",d", ','), ["a", "b,c", "d"]);
    }

    #[test]
    fn reads_a_doubled_quote_as_one_quote() {
        assert_eq!(
            row_fields("a,\"say \"\"hi\"\"\",c", ','),
            ["a", "say \"hi\"", "c"]
        );
    }

    #[test]
    fn keeps_a_newline_that_is_inside_quotes_on_one_line() {
        assert_eq!(
            split_csv_lines("a,b\n\"one\ntwo\",d\n"),
            ["a,b", "\"one\ntwo\",d"]
        );
    }

    #[test]
    fn trims_a_quoted_field_padding_and_all() {
        // Quoting normally means "keep this exactly", so losing the spaces
        // is arguably wrong - but it is what the importer has always done.
        assert_eq!(row_fields("a,\"  padded  \",c", ','), ["a", "padded", "c"]);
    }

    #[test]
    fn drops_fields_beyond_the_number_of_headers() {
        let parsed = parse_csv("h1,h2\nv1,v2,v3\n", true);
        assert_eq!(parsed.rows.len(), 1);
        assert_eq!(parsed.rows[0]["h1"], json!("v1"));
        assert_eq!(parsed.rows[0]["h2"], json!("v2"));
        assert!(parsed.rows[0].get("v3").is_none());
    }

    #[test]
    fn names_the_columns_when_there_is_no_header_row() {
        let parsed = parse_csv("x,y\n1,2\n", false);
        assert_eq!(parsed.headers, ["Column 1", "Column 2"]);
        assert_eq!(parsed.rows.len(), 2, "the first row is data, not headers");
        assert_eq!(parsed.rows[0]["Column 1"], json!("x"));
        assert_eq!(parsed.rows[0]["Column 2"], json!("y"));
    }

    #[test]
    fn a_semicolon_separated_file_splits_into_columns() {
        let parsed = parse_csv("Name;Price;Note\nApple;1,50;\"a;b\"\n", true);
        assert_eq!(parsed.headers, ["Name", "Price", "Note"]);
        assert_eq!(parsed.rows.len(), 1);
        assert_eq!(parsed.rows[0]["Name"], json!("Apple"));
        assert_eq!(parsed.rows[0]["Price"], json!("1,50"));
        assert_eq!(parsed.rows[0]["Note"], json!("a;b"));
    }

    #[test]
    fn commas_inside_an_unquoted_header_do_not_outvote_the_real_separator() {
        let parsed = parse_csv("Name, first;Name, last;City\nAnn;Lee;Paris\n", true);
        assert_eq!(parsed.headers, ["Name, first", "Name, last", "City"]);
    }

    #[test]
    fn a_tab_separated_file_is_detected() {
        let parsed = parse_csv("a\tb\n1,5\t2\n", true);
        assert_eq!(parsed.rows.len(), 1);
        assert_eq!(parsed.rows[0]["a"], json!("1,5"));
        assert_eq!(parsed.rows[0]["b"], json!("2"));
    }

    #[test]
    fn blank_lines_are_dropped_and_missing_fields_are_empty() {
        let parsed = parse_csv("h1,h2\n\nv1\n   \nv2,v2\n", true);
        assert_eq!(parsed.rows.len(), 2);
        assert_eq!(parsed.rows[0]["h1"], json!("v1"));
        assert_eq!(parsed.rows[0]["h2"], json!(""));
        assert_eq!(parsed.rows[1]["h2"], json!("v2"));
    }

    #[test]
    fn the_formula_mark_of_an_export_is_taken_off_once() {
        let parsed = parse_csv(
            "'=h,b,c,d,e\n'=1+1,'- item,''=x,'-5,'tis\n-5,@a,'\t=1,',''\n",
            true,
        );
        assert_eq!(parsed.headers[0], "=h");
        let row = |i: usize| -> Vec<&str> {
            parsed
                .headers
                .iter()
                .map(|h| parsed.rows[i][h].as_str().unwrap())
                .collect()
        };
        assert_eq!(row(0), ["=1+1", "- item", "'=x", "'-5", "'tis"]);
        assert_eq!(row(1), ["-5", "@a", "=1", "'", "''"]);
    }

    #[test]
    fn duplicate_headers_share_the_last_value() {
        let parsed = parse_csv("A,A\nfirst,second\n", true);
        assert_eq!(parsed.unique_headers(), ["A"]);
        assert_eq!(parsed.rows[0]["A"], json!("second"));
    }

    #[test]
    fn empty_input_yields_nothing() {
        assert!(parse_csv("", true).is_empty());
        assert!(parse_csv("\n \n", true).is_empty());
        assert!(parse_csv("only,a,header\n", true).is_empty());
    }

    #[test]
    fn crlf_and_lone_cr_lines_split() {
        assert_eq!(split_csv_lines("a,b\r\nc,d\re,f"), ["a,b", "c,d", "e,f"]);
    }
}
