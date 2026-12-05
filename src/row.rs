use std::collections::BTreeMap;

use crate::coercer::{Cell, CellContext, Coercer, Email, Text};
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

    #[test]
    fn required_missing_and_bad_email_both_reported() {
        let f = FrozenImporter::freeze(&I).unwrap();
        let err = coerce_record(&f, 3, 4, &raw(&[("email", "nope")])).unwrap_err();
        assert_eq!(err.record, 3);
        let codes: Vec<_> = err.errors.iter().map(|e| e.code).collect();
        assert!(codes.contains(&"required"));
        assert!(codes.contains(&"email.invalid"));
    }
}
