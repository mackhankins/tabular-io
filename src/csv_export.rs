use crate::exporter::ExportRecord;

/// Synchronous CSV encoder. The runner owns all async writes; this only turns
/// headers/records into byte buffers using the `csv` crate's quoting.
#[allow(dead_code)] // consumed by the export runner (Task 6)
pub(crate) struct CsvEncoder;

impl CsvEncoder {
    #[allow(dead_code)] // consumed by the export runner (Task 6)
    pub(crate) fn new() -> Self {
        CsvEncoder
    }

    #[allow(dead_code)] // consumed by the export runner (Task 6)
    pub(crate) fn encode_header(&mut self, headers: &[&str]) -> Result<Vec<u8>, csv::Error> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(Vec::new());
        w.write_record(headers)?;
        // into_inner flushes; its IntoInnerError yields an io::Error, so wrap it
        // back into a csv::Error to match the return type.
        w.into_inner().map_err(|e| csv::Error::from(e.into_error()))
    }

    #[allow(dead_code)] // consumed by the export runner (Task 6)
    pub(crate) fn encode_page(&mut self, records: &[ExportRecord]) -> Result<Vec<u8>, csv::Error> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(Vec::new());
        for rec in records {
            w.write_record(rec.values.iter().map(|v| v.to_csv_field()))?;
        }
        // into_inner flushes; its IntoInnerError yields an io::Error, so wrap it
        // back into a csv::Error to match the return type.
        w.into_inner().map_err(|e| csv::Error::from(e.into_error()))
    }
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
        let mut enc = CsvEncoder::new();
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
        let mut enc = CsvEncoder::new();
        assert!(enc.encode_page(&[]).unwrap().is_empty());
    }
}
