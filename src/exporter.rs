use std::collections::BTreeSet;

use crate::export_value::ExportValue;
use crate::field::FieldKey;

pub struct ExportColumn<T> {
    pub key: FieldKey,
    pub header: String,
    extract: Box<dyn Fn(&T) -> ExportValue + Send + Sync>,
}

pub struct Exporter<T> {
    columns: Vec<ExportColumn<T>>,
    escape_csv_formulas: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportRecord {
    pub(crate) values: Vec<ExportValue>,
}

impl<T> Exporter<T> {
    pub fn new() -> Self {
        Exporter { columns: Vec::new(), escape_csv_formulas: false }
    }

    /// Declare a column: its field key, its header label, and a closure that pulls
    /// the cell value off a record. Header and extractor are co-located, so they
    /// cannot drift out of step.
    pub fn column(
        mut self,
        key: impl Into<String>,
        header: impl Into<String>,
        extract: impl Fn(&T) -> ExportValue + Send + Sync + 'static,
    ) -> Self {
        self.columns.push(ExportColumn {
            key: key.into(),
            header: header.into(),
            extract: Box::new(extract),
        });
        self
    }

    /// Opt in to CSV formula-injection escaping (default **off**). When on, CSV
    /// fields that begin with a formula trigger (`= + - @`, tab, CR, LF, or their
    /// full-width forms) and are not a plain number are prefixed with `'` so a
    /// spreadsheet treats them as text. No effect on XLSX output (its string cells
    /// are never evaluated as formulas). Leaving this off writes every field
    /// verbatim, which preserves exact round-tripping.
    pub fn escape_csv_formulas(mut self, yes: bool) -> Self {
        self.escape_csv_formulas = yes;
        self
    }

    pub(crate) fn escapes_csv_formulas(&self) -> bool {
        self.escape_csv_formulas
    }

    pub fn headers(&self) -> Vec<&str> {
        self.columns.iter().map(|c| c.header.as_str()).collect()
    }

    #[allow(dead_code)] // consumed by XLSX encoder (Task 6+)
    pub(crate) fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// Owned column keys in declared order — moved into the XLSX encoder so cell
    /// errors can name the offending column.
    #[allow(dead_code)] // consumed by XLSX encoder (Task 6+)
    pub(crate) fn column_keys(&self) -> Vec<String> {
        self.columns.iter().map(|c| c.key.clone()).collect()
    }

    /// Structural preflight. Returns a human-readable reason on failure; the runner
    /// maps it to `ExportAbort::Definition`. Format-specific limits (XLSX column
    /// count, sheet name) are checked in `run_xlsx`, not here.
    pub(crate) fn freeze(&self) -> Result<(), String> {
        if self.columns.is_empty() {
            return Err("exporter has no columns".to_owned());
        }
        let mut seen = BTreeSet::new();
        for c in &self.columns {
            if c.key.is_empty() {
                return Err("column key must not be empty".to_owned());
            }
            if !seen.insert(c.key.as_str()) {
                return Err(format!("duplicate column key: {}", c.key));
            }
        }
        Ok(())
    }

    pub(crate) fn render(&self, row: &T) -> ExportRecord {
        ExportRecord {
            values: self.columns.iter().map(|c| (c.extract)(row)).collect(),
        }
    }
}

impl<T> Default for Exporter<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct User { name: String, age: u32 }

    fn exporter() -> Exporter<User> {
        // Annotate the first closure param (and pin T on `new`) so inference does
        // not hit E0282 at field access before T is unified from the return type.
        Exporter::<User>::new()
            .column("name", "Name", |u: &User| u.name.as_str().into())
            .column("age", "Age", |u: &User| u.age.into())
    }

    #[test]
    fn headers_in_declared_order() {
        assert_eq!(exporter().headers(), vec!["Name", "Age"]);
    }

    #[test]
    fn render_aligns_values_to_columns() {
        let u = User { name: "Ada".into(), age: 36 };
        let rec = exporter().render(&u);
        assert_eq!(
            rec.values,
            vec![ExportValue::Text("Ada".into()), ExportValue::UInt(36)]
        );
    }

    #[test]
    fn freeze_rejects_zero_columns() {
        let e: Exporter<User> = Exporter::new();
        assert!(e.freeze().is_err());
    }

    #[test]
    fn freeze_rejects_empty_and_duplicate_keys() {
        let dup = Exporter::<User>::new()
            .column("k", "A", |_| ExportValue::Null)
            .column("k", "B", |_| ExportValue::Null);
        assert!(dup.freeze().is_err());

        let empty = Exporter::<User>::new().column("", "A", |_| ExportValue::Null);
        assert!(empty.freeze().is_err());
    }

    #[test]
    fn freeze_accepts_valid() {
        assert!(exporter().freeze().is_ok());
    }

    #[test]
    fn escape_csv_formulas_defaults_to_false() {
        assert!(!exporter().escapes_csv_formulas());
    }

    #[test]
    fn escape_csv_formulas_setter_sets_flag() {
        assert!(exporter().escape_csv_formulas(true).escapes_csv_formulas());
    }

    #[test]
    fn escape_csv_formulas_chains_with_column_in_any_order() {
        let before_column = Exporter::<User>::new()
            .escape_csv_formulas(true)
            .column("name", "Name", |u: &User| u.name.as_str().into());
        assert!(before_column.escapes_csv_formulas());

        let after_column = Exporter::<User>::new()
            .column("name", "Name", |u: &User| u.name.as_str().into())
            .escape_csv_formulas(true);
        assert!(after_column.escapes_csv_formulas());
    }
}
