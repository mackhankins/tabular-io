use rust_xlsxwriter::{Format, Workbook, XlsxError};

use crate::export_value::{date_in_xlsx_range, ExportValue, XLSX_INT_EXACT_LIMIT};
use crate::exporter::ExportRecord;

/// XLSX supports 1,048,576 rows total; one is the header, leaving this many data rows.
// Used by `run_xlsx` (gated on "xlsx-export"); this module itself is not
// feature-gated, so without the feature this const is genuinely unused.
#[cfg_attr(not(feature = "xlsx-export"), allow(dead_code))]
pub(crate) const MAX_XLSX_DATA_ROWS: usize = 1_048_575;

/// Build a single-sheet XLSX workbook in memory and serialize it to bytes.
/// Synchronous (the runner calls this inside `spawn_blocking`). Errors are strings
/// carrying row/column context so an aborted report can name the offending cell.
// Used by `run_xlsx` (gated on "xlsx-export"); see note on MAX_XLSX_DATA_ROWS above.
#[cfg_attr(not(feature = "xlsx-export"), allow(dead_code))]
pub(crate) fn build_workbook(
    headers: &[String],
    keys: &[String],
    records: &[ExportRecord],
    sheet: &str,
) -> Result<Vec<u8>, String> {
    // Enforce the row limit up front — blank-only rows never touch the writer's
    // own dimension checks, so an oversized blank export would otherwise "succeed".
    if records.len() > MAX_XLSX_DATA_ROWS {
        return Err(format!(
            "xlsx supports at most {MAX_XLSX_DATA_ROWS} data rows; got {}",
            records.len()
        ));
    }

    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(sheet).map_err(|e| format!("sheet name: {e}"))?;

    let date_fmt = Format::new().set_num_format("yyyy\\-mm\\-dd");
    let datetime_fmt = Format::new().set_num_format("yyyy\\-mm\\-dd\\ hh:mm:ss");

    for (col, header) in headers.iter().enumerate() {
        ws.write_string(0, col as u16, header)
            .map_err(|e| format!("header column {col}: {e}"))?;
    }

    for (r, record) in records.iter().enumerate() {
        let row = (r + 1) as u32;
        for (c, value) in record.values.iter().enumerate() {
            write_cell(ws, row, c as u16, value, &date_fmt, &datetime_fmt).map_err(|e| {
                let key = keys.get(c).map(|s| s.as_str()).unwrap_or("?");
                format!("row {}, column `{}`: {e}", r + 1, key)
            })?;
        }
    }

    wb.save_to_buffer().map_err(|e| format!("xlsx serialize: {e}"))
}

fn write_cell(
    ws: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    value: &ExportValue,
    date_fmt: &Format,
    datetime_fmt: &Format,
) -> Result<(), XlsxError> {
    use chrono::Timelike;
    match value {
        // Null and empty text both become a blank cell: the writer cannot store an
        // empty string distinct from blank.
        ExportValue::Null => Ok(()),
        ExportValue::Text(s) if s.is_empty() => Ok(()),
        ExportValue::Text(s) => ws.write_string(row, col, s).map(|_| ()),
        ExportValue::Bool(b) => ws.write_boolean(row, col, *b).map(|_| ()),
        ExportValue::Int(i) => write_int(ws, row, col, *i as i128, &i.to_string()),
        ExportValue::UInt(u) => write_int(ws, row, col, *u as i128, &u.to_string()),
        ExportValue::Float(f) => {
            if f.is_finite() {
                ws.write_number(row, col, *f).map(|_| ())
            } else {
                ws.write_string(row, col, &ExportValue::Float(*f).to_csv_field()).map(|_| ())
            }
        }
        ExportValue::Date(d) => {
            if date_in_xlsx_range(d) {
                ws.write_date_with_format(row, col, *d, date_fmt).map(|_| ())
            } else {
                ws.write_string(row, col, &d.format("%Y-%m-%d").to_string()).map(|_| ())
            }
        }
        ExportValue::DateTime(dt) => {
            // Normalize sub-seconds at the encoding boundary regardless of how the
            // value was constructed, so XLSX matches CSV's second grain.
            let dt = dt.with_nanosecond(0).unwrap_or(*dt);
            if date_in_xlsx_range(&dt.date()) {
                ws.write_datetime_with_format(row, col, dt, datetime_fmt).map(|_| ())
            } else {
                ws.write_string(row, col, &dt.format("%Y-%m-%d %H:%M:%S").to_string()).map(|_| ())
            }
        }
    }
}

fn write_int(
    ws: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    magnitude_source: i128,
    text: &str,
) -> Result<(), XlsxError> {
    if magnitude_source.abs() <= XLSX_INT_EXACT_LIMIT {
        ws.write_number(row, col, magnitude_source as f64).map(|_| ())
    } else {
        ws.write_string(row, col, text).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Data, Reader, Xlsx};
    use chrono::{NaiveDate, Timelike};
    use std::io::Cursor;

    fn rec(vals: Vec<ExportValue>) -> ExportRecord {
        ExportRecord { values: vals }
    }

    /// Build with keys = headers and sheet "Sheet1" for brevity.
    fn build(headers: &[&str], records: &[ExportRecord]) -> Result<Vec<u8>, String> {
        let h: Vec<String> = headers.iter().map(|s| s.to_string()).collect();
        build_workbook(&h, &h, records, "Sheet1")
    }

    fn read_back(bytes: Vec<u8>) -> Vec<Vec<Data>> {
        let mut wb: Xlsx<_> = calamine::open_workbook_from_rs(Cursor::new(bytes)).unwrap();
        let range = wb.worksheet_range("Sheet1").unwrap();
        range.rows().map(|r| r.to_vec()).collect()
    }

    #[test]
    fn writes_typed_cells() {
        let bytes = build(
            &["N", "F", "B"],
            &[rec(vec![ExportValue::Int(42), ExportValue::Float(1.5), ExportValue::Bool(true)])],
        )
        .unwrap();
        let rows = read_back(bytes);
        assert_eq!(rows[0], vec![Data::String("N".into()), Data::String("F".into()), Data::String("B".into())]);
        assert_eq!(rows[1][0], Data::Float(42.0));
        assert_eq!(rows[1][1], Data::Float(1.5));
        assert_eq!(rows[1][2], Data::Bool(true));
    }

    #[test]
    fn big_integer_falls_back_to_text() {
        let big = (1i64 << 53) + 1; // beyond exact f64 range
        let bytes = build(&["x"], &[rec(vec![ExportValue::Int(big)])]).unwrap();
        assert_eq!(read_back(bytes)[1][0], Data::String(big.to_string()));
    }

    #[test]
    fn non_finite_float_is_token_text() {
        let bytes = build(&["x"], &[rec(vec![ExportValue::Float(f64::NAN)])]).unwrap();
        assert_eq!(read_back(bytes)[1][0], Data::String("NaN".into()));
    }

    #[test]
    fn in_range_date_is_datetime_out_of_range_is_text() {
        let good = NaiveDate::from_ymd_opt(2020, 1, 2).unwrap();
        let bad = NaiveDate::from_ymd_opt(1850, 1, 1).unwrap();
        let bytes = build(
            &["d"],
            &[rec(vec![ExportValue::Date(good)]), rec(vec![ExportValue::Date(bad)])],
        )
        .unwrap();
        let rows = read_back(bytes);
        assert!(matches!(rows[1][0], Data::DateTime(_)));
        assert_eq!(rows[2][0], Data::String("1850-01-01".into()));
    }

    #[test]
    fn empty_text_and_null_are_blank_within_a_populated_row() {
        // A trailing non-empty cell preserves the row extent; calamine trims rows
        // that are entirely empty, so a bare blank-only row would have no row[1].
        let bytes = build(
            &["a", "b", "c"],
            &[rec(vec![ExportValue::Text(String::new()), ExportValue::Null, ExportValue::Text("x".into())])],
        )
        .unwrap();
        let rows = read_back(bytes);
        assert_eq!(rows[1][0], Data::Empty);
        assert_eq!(rows[1][1], Data::Empty);
        assert_eq!(rows[1][2], Data::String("x".into()));
    }

    #[test]
    fn datetime_subsecond_is_truncated_in_xlsx() {
        // Construct a fractional DateTime DIRECTLY (bypassing From truncation): the
        // encoder must still drop sub-seconds so XLSX matches CSV's second grain.
        let dt = NaiveDate::from_ymd_opt(2020, 1, 2).unwrap().and_hms_milli_opt(3, 4, 5, 678).unwrap();
        let bytes = build(&["t"], &[rec(vec![ExportValue::DateTime(dt)])]).unwrap();
        let rows = read_back(bytes);
        let Data::DateTime(excel) = &rows[1][0] else { panic!("expected a datetime cell") };
        let got = excel.as_datetime().unwrap();
        assert_eq!(got.time().second(), 5);
        assert_eq!(got.time().nanosecond(), 0);
    }

    #[test]
    fn oversized_export_is_rejected_before_writing() {
        let records = vec![rec(vec![ExportValue::Null]); MAX_XLSX_DATA_ROWS + 1];
        let err = build(&["x"], &records).unwrap_err();
        assert!(err.contains("rows"));
    }

    #[test]
    fn overlong_string_errors_with_cell_context() {
        let long = "x".repeat(32_768); // XLSX max cell string length is 32,767
        let err = build(&["label"], &[rec(vec![ExportValue::Text(long)])]).unwrap_err();
        assert!(err.contains("row 1"));
        assert!(err.contains("label"));
    }
}
