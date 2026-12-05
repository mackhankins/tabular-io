use std::io::Cursor;

use calamine::{Data, Reader, Xlsx, open_workbook_from_rs};
use chrono::{NaiveDateTime, Timelike};

use crate::csv_source::RawRecord;
use crate::error::{ImportError, Stage};

/// One worksheet, parsed into the same header + record shape the CSV source
/// produces, so every mapping / coercion / validation stage works unchanged.
pub struct SheetData {
    pub headers: Vec<String>,
    pub records: Vec<RawRecord>,
}

fn xlsx_err(msg: impl Into<String>) -> ImportError {
    ImportError {
        stage: Stage::Coercion,
        code: "xlsx.unreadable",
        field: None,
        message: msg.into(),
    }
}

/// List the worksheet names in an xlsx workbook, in file order. This drives the
/// sheet-selection step when a workbook has more than one sheet.
pub fn list_sheets(bytes: &[u8]) -> Result<Vec<String>, ImportError> {
    let workbook: Xlsx<_> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|e| xlsx_err(format!("not a readable xlsx workbook: {e}")))?;
    Ok(workbook.sheet_names().to_vec())
}

/// Parse one worksheet into a `SheetData`. The first row is treated as headers
/// (not a data record); `record` counts data rows from 1 and `line` is the 1-based
/// worksheet row number (so the first data row is line 2, after the header).
pub fn parse_sheet(bytes: &[u8], sheet: &str) -> Result<SheetData, ImportError> {
    let mut workbook: Xlsx<_> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|e| xlsx_err(format!("not a readable xlsx workbook: {e}")))?;
    let range = workbook
        .worksheet_range(sheet)
        .map_err(|e| xlsx_err(format!("could not read sheet `{sheet}`: {e}")))?;

    // Calamine's range begins at the first non-empty worksheet row, so account for any
    // leading empty rows when reporting 1-based physical line numbers.
    let start_row = range.start().map_or(0, |(row, _)| row as u64);

    let mut rows = range.rows();
    let headers = match rows.next() {
        Some(row) => row.iter().map(cell_to_string).collect(),
        None => Vec::new(),
    };

    let mut records = Vec::new();
    for (index, row) in rows.enumerate() {
        records.push(RawRecord {
            record: index as u64 + 1,
            // header is worksheet row `start_row + 1`; the first data row follows it.
            line: start_row + index as u64 + 2,
            fields: row.iter().map(cell_to_string).collect(),
        });
    }

    Ok(SheetData { headers, records })
}

/// The worksheet to read: the explicitly requested one when non-empty, otherwise the
/// workbook's first sheet. An unreadable workbook yields an empty name, which
/// [`parse_sheet`] then reports as an unreadable-sheet error.
pub fn resolve_sheet(bytes: &[u8], requested: Option<&str>) -> String {
    if let Some(name) = requested
        && !name.is_empty()
    {
        return name.to_string();
    }
    list_sheets(bytes)
        .ok()
        .and_then(|s| s.into_iter().next())
        .unwrap_or_default()
}

/// Render a cell as the canonical string the downstream pipeline expects. Dates
/// become ISO strings so an Excel serial date reads the same as a typed CSV date.
fn cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => format_float(*f),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt.as_datetime().map(format_datetime).unwrap_or_else(|| dt.to_string()),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#ERROR:{e:?}"),
    }
}

fn format_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        (f as i64).to_string()
    } else {
        f.to_string()
    }
}

fn format_datetime(dt: NaiveDateTime) -> String {
    if dt.hour() == 0 && dt.minute() == 0 && dt.second() == 0 {
        dt.format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::Workbook;

    fn sample_workbook() -> Vec<u8> {
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("People").unwrap();
        ws.write_string(0, 0, "name").unwrap();
        ws.write_string(0, 1, "email").unwrap();
        ws.write_string(1, 0, "Ada Lovelace").unwrap();
        ws.write_string(1, 1, "ada@example.io").unwrap();
        ws.write_string(2, 0, "Grace Hopper").unwrap();
        ws.write_string(2, 1, "grace@example.io").unwrap();
        wb.add_worksheet().set_name("Archive").unwrap();
        wb.save_to_buffer().unwrap()
    }

    #[test]
    fn lists_sheets_in_order() {
        let bytes = sample_workbook();
        assert_eq!(list_sheets(&bytes).unwrap(), vec!["People", "Archive"]);
    }

    #[test]
    fn parses_headers_and_records_from_a_sheet() {
        let bytes = sample_workbook();
        let data = parse_sheet(&bytes, "People").unwrap();
        assert_eq!(data.headers, vec!["name", "email"]);
        assert_eq!(data.records.len(), 2);
        assert_eq!(data.records[0].record, 1);
        assert_eq!(data.records[0].line, 2);
        assert_eq!(data.records[0].fields, vec!["Ada Lovelace", "ada@example.io"]);
        assert_eq!(data.records[1].fields[0], "Grace Hopper");
    }

    #[test]
    fn line_numbers_account_for_leading_empty_rows() {
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("People").unwrap();
        // Header on worksheet row 5 (0-based row 4); data on rows 6 and 7.
        ws.write_string(4, 0, "name").unwrap();
        ws.write_string(4, 1, "email").unwrap();
        ws.write_string(5, 0, "Ada").unwrap();
        ws.write_string(5, 1, "ada@example.io").unwrap();
        ws.write_string(6, 0, "Grace").unwrap();
        ws.write_string(6, 1, "grace@example.io").unwrap();
        let bytes = wb.save_to_buffer().unwrap();

        let data = parse_sheet(&bytes, "People").unwrap();
        assert_eq!(data.headers, vec!["name", "email"]);
        assert_eq!(data.records[0].record, 1);
        assert_eq!(data.records[0].line, 6, "first data row is physical worksheet line 6");
        assert_eq!(data.records[1].line, 7);
    }

    #[test]
    fn unknown_sheet_is_an_error() {
        let bytes = sample_workbook();
        let err = parse_sheet(&bytes, "Nope").err().unwrap();
        assert_eq!(err.code, "xlsx.unreadable");
    }

    #[test]
    fn numeric_cells_render_without_trailing_zeros() {
        assert_eq!(format_float(42.0), "42");
        assert_eq!(format_float(42.5), "42.5");
    }

    #[test]
    fn resolve_sheet_prefers_the_requested_name() {
        let bytes = sample_workbook();
        assert_eq!(resolve_sheet(&bytes, Some("Archive")), "Archive");
    }

    #[test]
    fn resolve_sheet_falls_back_to_first_when_absent_or_empty() {
        let bytes = sample_workbook();
        assert_eq!(resolve_sheet(&bytes, None), "People");
        assert_eq!(resolve_sheet(&bytes, Some("")), "People");
    }

    #[test]
    fn resolve_sheet_on_an_unreadable_workbook_is_empty() {
        assert_eq!(resolve_sheet(b"not a workbook", None), "");
    }
}
