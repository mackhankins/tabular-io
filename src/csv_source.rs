use crate::error::{ImportError, Stage};

pub struct RawRecord {
    pub record: u64,
    pub line: u64,
    pub fields: Vec<String>,
}

pub struct CsvData {
    pub headers: Vec<String>,
    pub records: Vec<RawRecord>,
}

fn parse_err(msg: impl Into<String>) -> ImportError {
    ImportError {
        stage: Stage::Coercion,
        code: "csv.malformed",
        field: None,
        message: msg.into(),
    }
}

/// Detect the field delimiter from the header line. Comma is the default; `;`, tab, or
/// `|` only win if one appears **strictly more often** than commas in the header, so a
/// comma file whose values happen to contain a `;` still parses as comma-delimited.
fn detect_delimiter(text: &str) -> u8 {
    let header = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let count = |delimiter: u8| header.bytes().filter(|&b| b == delimiter).count();
    let commas = count(b',');
    (*b";\t|")
        .into_iter()
        .map(|d| (d, count(d)))
        .filter(|&(_, n)| n > commas)
        .max_by_key(|&(_, n)| n)
        .map_or(b',', |(d, _)| d)
}

/// Parse decoded CSV text, auto-detecting the delimiter (`,`, `;`, tab, or `|`). Header
/// row is line 1 and is not a data record. `record` counts data rows from 1; `line` is the
/// record's starting physical line.
///
/// Quoting follows RFC 4180 leniently: an unterminated quote reads to end of input rather
/// than being rejected, and rows may have a varying number of fields (a short row yields
/// absent cells, which a required field then fails on). It does not strictly reject
/// malformed quoting.
pub fn parse_csv(text: &str) -> Result<CsvData, ImportError> {
    parse_csv_with(text, detect_delimiter(text))
}

/// Parse decoded CSV text with an explicit `delimiter`. See [`parse_csv`].
pub fn parse_csv_with(text: &str, delimiter: u8) -> Result<CsvData, ImportError> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes());

    let headers = match reader.headers() {
        Ok(h) => h.iter().map(|s| s.to_owned()).collect::<Vec<_>>(),
        Err(e) => return Err(parse_err(format!("could not read headers: {e}"))),
    };

    let mut records = Vec::new();
    for (index, result) in reader.records().enumerate() {
        let rec = result.map_err(|e| parse_err(format!("malformed CSV record: {e}")))?;
        let line = rec.position().map(|p| p.line()).unwrap_or(0);
        records.push(RawRecord {
            record: index as u64 + 1,
            line,
            fields: rec.iter().map(|s| s.to_owned()).collect(),
        });
    }

    Ok(CsvData { headers, records })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_and_records() {
        let data = parse_csv("name,email\nAnn,a@b.co\nBob,b@c.co\n").unwrap();
        assert_eq!(data.headers, vec!["name", "email"]);
        assert_eq!(data.records.len(), 2);
        assert_eq!(data.records[0].record, 1);
        assert_eq!(data.records[0].fields, vec!["Ann", "a@b.co"]);
        assert_eq!(data.records[1].record, 2);
    }

    #[test]
    fn supports_quoted_multiline_field() {
        let data = parse_csv("name,note\n\"Ann\",\"line1\nline2\"\n").unwrap();
        assert_eq!(data.records.len(), 1);
        assert_eq!(data.records[0].fields[1], "line1\nline2");
    }

    #[test]
    fn empty_input_has_no_headers_no_records() {
        let data = parse_csv("").unwrap();
        assert!(data.headers.is_empty());
        assert!(data.records.is_empty());
    }

    #[test]
    fn auto_detects_semicolon_tab_and_pipe_delimiters() {
        for (text, label) in [
            ("name;email\nAnn;a@b.co\nBob;b@c.co\n", "semicolon"),
            ("name\temail\nAnn\ta@b.co\nBob\tb@c.co\n", "tab"),
            ("name|email\nAnn|a@b.co\nBob|b@c.co\n", "pipe"),
        ] {
            let data = parse_csv(text).unwrap();
            assert_eq!(data.headers, vec!["name", "email"], "{label} header");
            assert_eq!(data.records.len(), 2, "{label} rows");
            assert_eq!(data.records[0].fields, vec!["Ann", "a@b.co"], "{label} row 1");
        }
    }

    #[test]
    fn comma_stays_the_default_even_when_a_field_contains_a_semicolon() {
        // A comma file whose values contain `;` must still parse as comma-delimited.
        let data = parse_csv("name,note\nAnn,\"a; b; c\"\n").unwrap();
        assert_eq!(data.headers, vec!["name", "note"]);
        assert_eq!(data.records[0].fields, vec!["Ann", "a; b; c"]);
    }

    #[test]
    fn a_single_column_file_has_no_delimiter() {
        let data = parse_csv("email\na@b.co\nb@c.co\n").unwrap();
        assert_eq!(data.headers, vec!["email"]);
        assert_eq!(data.records.len(), 2);
        assert_eq!(data.records[0].fields, vec!["a@b.co"]);
    }
}
