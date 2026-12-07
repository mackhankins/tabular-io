use crate::exporter::ExportRecord;

/// Synchronous CSV encoder. The runner owns all async writes; this only turns
/// headers/records into byte buffers using the `csv` crate's quoting.
pub(crate) struct CsvEncoder {
    escape_formulas: bool,
}

impl CsvEncoder {
    pub(crate) fn new(escape_formulas: bool) -> Self {
        CsvEncoder { escape_formulas }
    }

    pub(crate) fn encode_header(&mut self, headers: &[&str]) -> Result<Vec<u8>, csv::Error> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(Vec::new());
        if self.escape_formulas {
            w.write_record(headers.iter().map(|h| escape_formula(h.to_string())))?;
        } else {
            w.write_record(headers)?;
        }
        // into_inner flushes; its IntoInnerError yields an io::Error, so wrap it
        // back into a csv::Error to match the return type.
        w.into_inner().map_err(|e| csv::Error::from(e.into_error()))
    }

    pub(crate) fn encode_page(&mut self, records: &[ExportRecord]) -> Result<Vec<u8>, csv::Error> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(Vec::new());
        for rec in records {
            if self.escape_formulas {
                w.write_record(rec.values.iter().map(|v| escape_formula(v.to_csv_field())))?;
            } else {
                w.write_record(rec.values.iter().map(|v| v.to_csv_field()))?;
            }
        }
        // into_inner flushes; its IntoInnerError yields an io::Error, so wrap it
        // back into a csv::Error to match the return type.
        w.into_inner().map_err(|e| csv::Error::from(e.into_error()))
    }
}

/// Prefix a leading `'` iff `s` starts with a formula trigger and is not a plain
/// number. Consumes `s`; only allocates a new String when it actually prefixes.
fn escape_formula(s: String) -> String {
    const TRIGGERS: &[char] = &['=', '+', '-', '@', '\t', '\r', '\n', '＝', '＋', '－', '＠'];
    match s.chars().next() {
        Some(c) if TRIGGERS.contains(&c) && !is_plain_number(&s) => {
            let mut out = String::with_capacity(s.len() + 1);
            out.push('\'');
            out.push_str(&s);
            out
        }
        _ => s,
    }
}

/// `^-?\d+(\.\d+)?$` — hand-rolled to avoid a regex/lazy-init in the field path.
fn is_plain_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'-' { i += 1; }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    if i == int_start { return false; }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        if i == frac_start { return false; }
    }
    i == b.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_value::ExportValue;

    fn rec(vals: Vec<ExportValue>) -> ExportRecord {
        ExportRecord { values: vals }
    }

    #[test]
    fn header_then_rows_with_quoting() {
        let mut enc = CsvEncoder::new(false);
        let header = enc.encode_header(&["Name", "Note"]).unwrap();
        assert_eq!(String::from_utf8(header).unwrap(), "Name,Note\n");

        let page = enc
            .encode_page(&[
                rec(vec![ExportValue::Text("Ada".into()), ExportValue::Int(1)]),
                rec(vec![
                    ExportValue::Text("a,b".into()),
                    ExportValue::Null,
                ]),
            ])
            .unwrap();
        assert_eq!(
            String::from_utf8(page).unwrap(),
            "Ada,1\n\"a,b\",\n"
        );
    }

    #[test]
    fn empty_page_is_empty_bytes() {
        let mut enc = CsvEncoder::new(false);
        assert!(enc.encode_page(&[]).unwrap().is_empty());
    }

    #[test]
    fn escaping_off_writes_formula_like_fields_verbatim() {
        let mut enc = CsvEncoder::new(false);
        let page = enc
            .encode_page(&[rec(vec![ExportValue::Text("=cmd".into())])])
            .unwrap();
        assert_eq!(String::from_utf8(page).unwrap(), "=cmd\n");
    }

    #[test]
    fn escaping_on_prefixes_formula_triggers_in_data_cells() {
        let mut enc = CsvEncoder::new(true);
        let page = enc
            .encode_page(&[
                rec(vec![ExportValue::Text("=cmd".into())]),
                rec(vec![ExportValue::Text("-2+3".into())]),
                rec(vec![ExportValue::Text("@x".into())]),
                rec(vec![ExportValue::Text("+1-800".into())]),
            ])
            .unwrap();
        assert_eq!(
            String::from_utf8(page).unwrap(),
            "'=cmd\n'-2+3\n'@x\n'+1-800\n"
        );
    }

    #[test]
    fn escaping_on_spares_plain_numbers_and_ordinary_text() {
        let mut enc = CsvEncoder::new(true);
        let page = enc
            .encode_page(&[
                rec(vec![ExportValue::Text("-5".into())]),
                rec(vec![ExportValue::Text("3.14".into())]),
                rec(vec![ExportValue::Text("Ada".into())]),
            ])
            .unwrap();
        assert_eq!(String::from_utf8(page).unwrap(), "-5\n3.14\nAda\n");
    }

    #[test]
    fn escaping_on_prefixes_formula_triggers_in_header_cells() {
        let mut enc = CsvEncoder::new(true);
        let header = enc.encode_header(&["=Total"]).unwrap();
        assert_eq!(String::from_utf8(header).unwrap(), "'=Total\n");
    }

    #[test]
    fn is_plain_number_accepts_integers_and_decimals_with_optional_sign() {
        for s in ["5", "-5", "3.14", "-0.5"] {
            assert!(is_plain_number(s), "expected {s:?} to be a plain number");
        }
    }

    #[test]
    fn is_plain_number_rejects_everything_else() {
        for s in ["", "-", "-2+3", "1.", ".5", "=5", "5a"] {
            assert!(!is_plain_number(s), "expected {s:?} to NOT be a plain number");
        }
    }

    #[test]
    fn escapes_control_and_fullwidth_and_bare_minus() {
        let mut enc = CsvEncoder::new(true);
        let page = enc
            .encode_page(&[
                rec(vec![ExportValue::Text("\t=2+5".into())]),
                rec(vec![ExportValue::Text("\rx".into())]),
                rec(vec![ExportValue::Text("＝cmd".into())]),
                rec(vec![ExportValue::Text("-".into())]),
                rec(vec![ExportValue::Text("5".into())]),
                rec(vec![ExportValue::Text("-5".into())]),
            ])
            .unwrap();

        // The CSV writer outputs each record as a single field followed by newline.
        // Split by newline to get individual records. Since the terminator is \n,
        // the final byte should be \n, so the last element after split is empty.
        let mut records = Vec::new();
        let mut current = Vec::new();
        let mut i = 0;

        while i < page.len() {
            let b = page[i];
            if b == b'\n' {
                // End of record
                if !current.is_empty() || i > 0 && page[i - 1] != b'\n' {
                    records.push(current.clone());
                    current.clear();
                }
            } else {
                current.push(b);
            }
            i += 1;
        }

        // The fields may be quoted by the CSV writer if they contain special chars.
        // We need to unquote them to get the actual values.
        let unquote = |s: &str| -> String {
            if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
                s[1..s.len() - 1].to_string()
            } else {
                s.to_string()
            }
        };

        assert_eq!(records.len(), 6, "Expected 6 records, got {}", records.len());

        for (i, rec) in records.iter().enumerate() {
            let field = unquote(&String::from_utf8_lossy(rec));

            match i {
                0 => {
                    // TAB-leading field → escaped with leading quote followed by tab
                    let mut chars = field.chars();
                    assert_eq!(
                        chars.next(),
                        Some('\''),
                        "record 0 should start with '"
                    );
                    assert_eq!(chars.next(), Some('\t'), "record 0 should have tab as 2nd char");
                }
                1 => {
                    // CR-leading field → escaped with leading quote followed by CR
                    let mut chars = field.chars();
                    assert_eq!(
                        chars.next(),
                        Some('\''),
                        "record 1 should start with '"
                    );
                    assert_eq!(chars.next(), Some('\r'), "record 1 should have CR as 2nd char");
                }
                2 => {
                    // Full-width equals → escaped with leading quote
                    assert_eq!(field, "'＝cmd", "record 2 mismatch");
                }
                3 => {
                    // Bare minus → escaped with leading quote
                    assert_eq!(field, "'-", "record 3 mismatch");
                }
                4 => {
                    // "5" → NOT escaped (plain number)
                    assert_eq!(field, "5", "record 4 mismatch");
                }
                5 => {
                    // "-5" → NOT escaped (plain number with sign)
                    assert_eq!(field, "-5", "record 5 mismatch");
                }
                _ => panic!("unexpected record index {}", i),
            }
        }
    }
}
