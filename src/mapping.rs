use std::collections::BTreeMap;

use crate::error::{ImportError, Stage};
use crate::field::FieldKey;
use crate::importer::FrozenImporter;

#[derive(Debug)]
pub struct ColumnMap {
    by_key: BTreeMap<FieldKey, usize>,
}

impl ColumnMap {
    pub fn by_key(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&FieldKey, &usize)> {
        self.by_key.iter()
    }
}

pub fn normalize_header(h: &str) -> String {
    let lowered = h.trim().to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut prev_sep = false;
    for ch in lowered.chars() {
        if ch.is_whitespace() || ch == '_' {
            if !prev_sep && !out.is_empty() {
                out.push(' ');
            }
            prev_sep = true;
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Auto-map every field to a source column by key then `guess` alias. Rejects
/// ambiguity and unmapped required fields. Returns every mapping error at once.
pub fn auto_map(frozen: &FrozenImporter, headers: &[String]) -> Result<ColumnMap, Vec<ImportError>> {
    build_map(frozen, headers, &BTreeMap::new())
}

/// Build a mapping with user overrides on top of auto-mapping. `overrides` maps a
/// field key to the column the user chose (`Some(index)`) or explicitly cleared
/// (`None`); fields absent from `overrides` fall back to auto-mapping. A `locked`
/// field may not be overridden. Validates range, ambiguity, competing targets, and
/// unmapped required fields, returning every error at once.
pub fn build_map(
    frozen: &FrozenImporter,
    headers: &[String],
    overrides: &BTreeMap<FieldKey, Option<usize>>,
) -> Result<ColumnMap, Vec<ImportError>> {
    let norm: Vec<String> = headers.iter().map(|h| normalize_header(h)).collect();
    let mut errors: Vec<ImportError> = Vec::new();
    let mut by_key: BTreeMap<FieldKey, usize> = BTreeMap::new();

    // Detect duplicate normalized headers up front (ambiguous source columns).
    for (i, h) in norm.iter().enumerate() {
        if !h.is_empty()
            && let Some(j) = norm.iter().position(|x| x == h)
            && j < i
        {
            errors.push(ImportError {
                stage: Stage::Mapping,
                code: "mapping.ambiguous",
                field: None,
                message: format!("duplicate header `{}`", headers[i]),
            });
        }
    }

    for field in frozen.fields() {
        let key = field.key();

        if let Some(choice) = overrides.get(key) {
            if !field.is_remappable() {
                errors.push(ImportError {
                    stage: Stage::Mapping,
                    code: "mapping.locked",
                    field: Some(key.to_owned()),
                    message: format!("field `{key}` is locked and cannot be remapped"),
                });
                continue;
            }
            match choice {
                Some(col) if *col >= headers.len() => errors.push(ImportError {
                    stage: Stage::Mapping,
                    code: "mapping.out_of_range",
                    field: Some(key.to_owned()),
                    message: format!("column {col} is out of range"),
                }),
                Some(col) => {
                    by_key.insert(key.to_owned(), *col);
                }
                None => {
                    if field.is_required() {
                        errors.push(required_unmapped(key));
                    }
                }
            }
            continue;
        }

        // No override: auto-match by key then guess aliases.
        let key_norm = normalize_header(key);
        let mut candidates: Vec<usize> = Vec::new();
        for (i, h) in norm.iter().enumerate() {
            if *h == key_norm || field.guesses().iter().any(|g| normalize_header(g) == *h) {
                candidates.push(i);
            }
        }
        match candidates.as_slice() {
            [] => {
                if field.is_required() {
                    errors.push(required_unmapped(key));
                }
            }
            [only] => {
                by_key.insert(key.to_owned(), *only);
            }
            _ => errors.push(ImportError {
                stage: Stage::Mapping,
                code: "mapping.ambiguous",
                field: Some(key.to_owned()),
                message: format!("field `{key}` matches multiple columns"),
            }),
        }
    }

    // Reject competing targets: two or more fields resolving to the same column.
    let mut by_index: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for (key, &idx) in &by_key {
        by_index.entry(idx).or_default().push(key.as_str());
    }
    for (idx, keys) in &by_index {
        if keys.len() > 1 {
            errors.push(ImportError {
                stage: Stage::Mapping,
                code: "mapping.ambiguous",
                field: None,
                message: format!("column {} is claimed by multiple fields: {}", idx, keys.join(", ")),
            });
        }
    }

    if errors.is_empty() {
        Ok(ColumnMap { by_key })
    } else {
        Err(errors)
    }
}

fn required_unmapped(key: &str) -> ImportError {
    ImportError {
        stage: Stage::Mapping,
        code: "mapping.required_unmapped",
        field: Some(key.to_owned()),
        message: format!("required field `{key}` has no matching column"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::ImportField;
    use crate::importer::{FrozenImporter, Importer};

    struct I;
    impl Importer for I {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").required().guess(["full name"]),
                ImportField::make("email").required().guess(["e-mail"]),
            ]
        }
    }

    fn frozen() -> FrozenImporter {
        FrozenImporter::freeze(&I).unwrap()
    }
    fn hs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn maps_exact_and_alias_to_indices() {
        let m = auto_map(&frozen(), &hs(&["Full Name", "E-Mail"])).unwrap();
        assert_eq!(m.by_key("name"), Some(0));
        assert_eq!(m.by_key("email"), Some(1));
    }

    #[test]
    fn unmapped_required_field_fails() {
        let errs = auto_map(&frozen(), &hs(&["name"])).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.code == "mapping.required_unmapped" && e.field.as_deref() == Some("email"))
        );
    }

    #[test]
    fn duplicate_headers_are_ambiguous() {
        let errs = auto_map(&frozen(), &hs(&["name", "name", "email"])).unwrap_err();
        assert!(errs.iter().any(|e| e.code == "mapping.ambiguous"));
    }

    struct CompetingTargets;
    impl Importer for CompetingTargets {
        fn fields(&self) -> Vec<ImportField> {
            // Both fields resolve to the same single "name" column: `name` by key,
            // `alias` via its guess alias.
            vec![
                ImportField::make("name").required(),
                ImportField::make("alias").required().guess(["name"]),
            ]
        }
    }

    #[test]
    fn competing_targets_on_one_column_are_ambiguous() {
        let frozen = FrozenImporter::freeze(&CompetingTargets).unwrap();
        let errs = auto_map(&frozen, &hs(&["name", "email"])).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.code == "mapping.ambiguous" && e.message.contains("name") && e.message.contains("alias"))
        );
    }

    struct WithLock;
    impl Importer for WithLock {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").required().guess(["full name"]),
                ImportField::make("email").required().guess(["e-mail"]).locked(),
            ]
        }
    }

    fn overrides(pairs: &[(&str, Option<usize>)]) -> std::collections::BTreeMap<FieldKey, Option<usize>> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn an_override_remaps_a_field_to_a_chosen_column() {
        let f = frozen();
        // Headers don't auto-match `name`; the user maps it to column 2 explicitly.
        let m = build_map(&f, &hs(&["x", "E-Mail", "Person"]), &overrides(&[("name", Some(2))])).unwrap();
        assert_eq!(m.by_key("name"), Some(2));
        assert_eq!(m.by_key("email"), Some(1)); // still auto-mapped
    }

    #[test]
    fn an_out_of_range_override_is_rejected() {
        let f = frozen();
        let errs = build_map(&f, &hs(&["name", "email"]), &overrides(&[("name", Some(9))])).unwrap_err();
        assert!(errs.iter().any(|e| e.code == "mapping.out_of_range"));
    }

    #[test]
    fn a_locked_field_cannot_be_overridden() {
        let f = FrozenImporter::freeze(&WithLock).unwrap();
        // `email` is locked; trying to remap it is rejected, even to a valid column.
        let errs = build_map(
            &f,
            &hs(&["name", "email", "contact"]),
            &overrides(&[("email", Some(2))]),
        )
        .unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.code == "mapping.locked" && e.field.as_deref() == Some("email"))
        );
    }

    #[test]
    fn a_locked_field_still_auto_maps_when_not_overridden() {
        let f = FrozenImporter::freeze(&WithLock).unwrap();
        let m = build_map(&f, &hs(&["name", "E-Mail"]), &overrides(&[("name", Some(0))])).unwrap();
        assert_eq!(m.by_key("email"), Some(1)); // locked field auto-mapped by its alias
    }
}
