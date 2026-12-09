use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime};

use crate::coercer::{Cell, CellContext, CellValue, Coercer, Email, Text};
use crate::error::{ImportError, RowErrors, Stage};
use crate::field::{FieldKey, FieldKind};
use crate::importer::FrozenImporter;

#[derive(Debug)]
pub struct CoercedRow {
    pub record: u64,
    pub line: u64,
    cells: BTreeMap<FieldKey, Cell>,
}

impl CoercedRow {
    pub fn get(&self, key: &str) -> Option<&Cell> {
        self.cells.get(key)
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        self.cells.get(key).map(|c| c.canonical.as_str())
    }

    /// The field's value if it was coerced to an integer, else `None` (absent key
    /// or a non-`Int` cell).
    pub fn int(&self, key: &str) -> Option<i64> {
        match &self.cells.get(key)?.value {
            CellValue::Int(v) => Some(*v),
            _ => None,
        }
    }
    /// The field's value if it was coerced to a float, else `None`.
    pub fn float(&self, key: &str) -> Option<f64> {
        match &self.cells.get(key)?.value {
            CellValue::Float(v) => Some(*v),
            _ => None,
        }
    }
    /// The field's value if it was coerced to a boolean, else `None`.
    pub fn bool(&self, key: &str) -> Option<bool> {
        match &self.cells.get(key)?.value {
            CellValue::Bool(v) => Some(*v),
            _ => None,
        }
    }
    /// The field's value if it was coerced to a date, else `None`.
    pub fn date(&self, key: &str) -> Option<NaiveDate> {
        match &self.cells.get(key)?.value {
            CellValue::Date(v) => Some(*v),
            _ => None,
        }
    }
    /// The field's value if it was coerced to a datetime, else `None`.
    pub fn datetime(&self, key: &str) -> Option<NaiveDateTime> {
        match &self.cells.get(key)?.value {
            CellValue::DateTime(v) => Some(*v),
            _ => None,
        }
    }
}

fn coercer_for(kind: &FieldKind) -> &dyn Coercer {
    match kind {
        FieldKind::Text => &Text,
        FieldKind::Email => &Email,
        FieldKind::Custom(c) => c.as_ref(),
    }
}

/// Coerce + structurally validate one record against the frozen definition.
/// A *missing* source value (`None`) and an *empty* string are distinct:
/// either fails a required field, but only a present value is coerced.
pub fn coerce_record(
    frozen: &FrozenImporter,
    record: u64,
    line: u64,
    raw_by_key: &BTreeMap<FieldKey, String>,
) -> Result<CoercedRow, RowErrors> {
    let mut cells = BTreeMap::new();
    let mut errors: Vec<ImportError> = Vec::new();

    for field in frozen.fields() {
        let key = field.key();
        let ctx = CellContext { field_key: key };
        let raw = raw_by_key.get(key);

        let present = raw.map(|s| !s.trim().is_empty()).unwrap_or(false);
        if !present {
            if field.is_required() {
                errors.push(ImportError {
                    stage: Stage::Structural,
                    code: "required",
                    field: Some(key.to_owned()),
                    message: "is required".into(),
                });
            }
            continue;
        }

        let raw = raw.expect("present implies Some");
        let cell = match coercer_for(&field.kind).coerce(raw, &ctx) {
            Ok(cell) => cell,
            Err(e) => {
                errors.push(e.at_field(Stage::Coercion, key));
                continue;
            }
        };

        let mut rule_failed = false;
        for rule in &field.rules {
            if let Err(e) = rule.check(&cell, &ctx) {
                errors.push(e.at_field(Stage::Structural, key));
                rule_failed = true;
            }
        }
        if !rule_failed {
            cells.insert(key.to_owned(), cell);
        }
    }

    if errors.is_empty() {
        Ok(CoercedRow { record, line, cells })
    } else {
        Err(RowErrors { record, line, errors })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::ImportField;
    use crate::importer::{FrozenImporter, Importer};
    use crate::rule::MaxLength;
    use std::collections::BTreeMap;

    struct I;
    impl Importer for I {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").text().required(),
                ImportField::make("email").email().required().rule(MaxLength(255)),
            ]
        }
    }

    fn raw(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn coerces_valid_row() {
        let f = FrozenImporter::freeze(&I).unwrap();
        let row = coerce_record(&f, 1, 2, &raw(&[("name", " Ann "), ("email", "a@b.co")])).unwrap();
        assert_eq!(row.text("name"), Some("Ann"));
        assert_eq!(row.text("email"), Some("a@b.co"));
    }

    struct Typed;
    impl Importer for Typed {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("age").int(),
                ImportField::make("score").float(),
                ImportField::make("active").bool(),
                ImportField::make("dob").date(),
                ImportField::make("seen").datetime(),
                ImportField::make("name").text(),
            ]
        }
    }

    #[test]
    fn typed_accessors_return_values_mismatch_and_absent_none() {
        let f = FrozenImporter::freeze(&Typed).unwrap();
        let row = coerce_record(
            &f,
            1,
            1,
            &raw(&[
                ("age", "42"),
                ("score", "3.5"),
                ("active", "true"),
                ("dob", "1981-09-13"),
                ("seen", "2020-01-02 03:04:05"),
                ("name", "Ann"),
            ]),
        )
        .unwrap();

        assert_eq!(row.int("age"), Some(42));
        assert_eq!(row.float("score"), Some(3.5));
        assert_eq!(row.bool("active"), Some(true));
        assert_eq!(row.date("dob"), chrono::NaiveDate::from_ymd_opt(1981, 9, 13));
        assert_eq!(
            row.datetime("seen"),
            Some(
                chrono::NaiveDate::from_ymd_opt(2020, 1, 2)
                    .unwrap()
                    .and_hms_opt(3, 4, 5)
                    .unwrap()
            )
        );

        // Canonical of a typed cell is still readable as text.
        assert_eq!(row.text("age"), Some("42"));
        // Wrong-type accessor → None.
        assert_eq!(row.int("name"), None);
        assert_eq!(row.float("age"), None);
        // Absent key → None.
        assert_eq!(row.int("missing"), None);
    }

    #[test]
    fn required_missing_and_bad_email_both_reported() {
        let f = FrozenImporter::freeze(&I).unwrap();
        let err = coerce_record(&f, 3, 4, &raw(&[("email", "nope")])).unwrap_err();
        assert_eq!(err.record, 3);
        let codes: Vec<_> = err.errors.iter().map(|e| e.code).collect();
        assert!(codes.contains(&"required"));
        assert!(codes.contains(&"email.invalid"));
    }

    #[test]
    fn typed_accessors_mismatch_and_absent_for_all_five() {
        let f = FrozenImporter::freeze(&Typed).unwrap();
        let row = coerce_record(&f, 1, 1, &raw(&[("name", "Ann")])).unwrap();
        // Every typed accessor on a text cell → None.
        assert_eq!(row.int("name"), None);
        assert_eq!(row.float("name"), None);
        assert_eq!(row.bool("name"), None);
        assert_eq!(row.date("name"), None);
        assert_eq!(row.datetime("name"), None);
        // Every typed accessor on an absent key → None.
        assert_eq!(row.int("missing"), None);
        assert_eq!(row.float("missing"), None);
        assert_eq!(row.bool("missing"), None);
        assert_eq!(row.date("missing"), None);
        assert_eq!(row.datetime("missing"), None);
    }

    struct ReqTyped;
    impl Importer for ReqTyped {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("age").int().required(),
                ImportField::make("score").float(), // optional
            ]
        }
    }

    #[test]
    fn required_typed_field_missing_empty_whitespace_all_report_required() {
        let f = FrozenImporter::freeze(&ReqTyped).unwrap();
        for input in [vec![], vec![("age", "")], vec![("age", "   ")]] {
            let err = coerce_record(&f, 1, 1, &raw(&input)).unwrap_err();
            assert!(
                err.errors
                    .iter()
                    .any(|e| e.code == "required" && e.field.as_deref() == Some("age")),
                "input {input:?} should report required"
            );
        }
    }

    #[test]
    fn optional_typed_field_absent_empty_or_whitespace_is_ok_and_accessor_none() {
        let f = FrozenImporter::freeze(&ReqTyped).unwrap();
        // Absent, empty, and whitespace-only optional inputs all coerce the row
        // successfully; `score` is treated as absent, so the accessor is None.
        for input in [
            vec![("age", "5")],
            vec![("age", "5"), ("score", "")],
            vec![("age", "5"), ("score", "   ")],
        ] {
            let row = coerce_record(&f, 1, 1, &raw(&input)).unwrap();
            assert_eq!(row.int("age"), Some(5));
            assert_eq!(row.float("score"), None, "input {input:?}");
        }
    }

    #[test]
    fn errors_accumulate_across_typed_fields() {
        let f = FrozenImporter::freeze(&Typed).unwrap();
        let err = coerce_record(&f, 1, 1, &raw(&[("age", "notint"), ("score", "notfloat")])).unwrap_err();
        let codes: Vec<_> = err.errors.iter().map(|e| e.code).collect();
        assert!(codes.contains(&"int.invalid"));
        assert!(codes.contains(&"float.invalid"));
    }

    struct DatePattern;
    impl Importer for DatePattern {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("d")
                    .date_format("%m/%d/%Y")
                    .rule(crate::rule::Pattern(regex::Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap())),
            ]
        }
    }

    #[test]
    fn structural_rule_sees_normalized_canonical_of_typed_cell() {
        let f = FrozenImporter::freeze(&DatePattern).unwrap();
        // Input is MM/DD/YYYY; the ISO-anchored pattern matches the *normalized*
        // canonical (`1981-09-13`), not the raw input (which would fail the pattern).
        let row = coerce_record(&f, 1, 1, &raw(&[("d", "09/13/1981")])).unwrap();
        assert_eq!(row.date("d"), chrono::NaiveDate::from_ymd_opt(1981, 9, 13));
        assert_eq!(row.text("d"), Some("1981-09-13"));
    }
}
