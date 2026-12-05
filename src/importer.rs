use std::collections::BTreeSet;

use crate::error::{ImportError, Stage};
use crate::field::ImportField;
use crate::matching::MatchField;

/// `Send + Sync`, like `RowSink`, so an `&dyn Importer` held across an `.await` by
/// `ImportRunner` doesn't make the caller's future non-`Send` (e.g. a laravel-rust
/// console command, whose `Command::handle` future must be `Send`).
pub trait Importer: Send + Sync {
    fn fields(&self) -> Vec<ImportField>;

    /// Fields that identify an existing record for match-or-create (default: none,
    /// i.e. insert-only). The declaration is metadata; a `RowSink` performs the
    /// actual match/update against the database.
    fn match_fields(&self) -> Vec<MatchField> {
        Vec::new()
    }
}

pub struct FrozenImporter {
    fields: Vec<ImportField>,
}

impl std::fmt::Debug for FrozenImporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrozenImporter")
            .field(
                "fields",
                &self.fields.iter().map(|field| field.key()).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl FrozenImporter {
    pub fn freeze(importer: &dyn Importer) -> Result<Self, ImportError> {
        let fields = importer.fields();
        let mut seen = BTreeSet::new();
        for f in &fields {
            if f.key().is_empty() {
                return Err(ImportError {
                    stage: Stage::Definition,
                    code: "definition.empty_key",
                    field: None,
                    message: "field keys must be non-empty".into(),
                });
            }
            if !seen.insert(f.key().to_owned()) {
                return Err(ImportError {
                    stage: Stage::Definition,
                    code: "definition.duplicate_key",
                    field: Some(f.key().to_owned()),
                    message: format!("duplicate field key `{}`", f.key()),
                });
            }
        }
        Ok(Self { fields })
    }

    pub fn fields(&self) -> &[ImportField] {
        &self.fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::ImportField;

    struct Dup;
    impl Importer for Dup {
        fn fields(&self) -> Vec<ImportField> {
            vec![ImportField::make("a"), ImportField::make("a")]
        }
    }
    struct Empty;
    impl Importer for Empty {
        fn fields(&self) -> Vec<ImportField> {
            vec![ImportField::make("")]
        }
    }
    struct Ok1;
    impl Importer for Ok1 {
        fn fields(&self) -> Vec<ImportField> {
            vec![ImportField::make("a"), ImportField::make("b")]
        }
    }

    #[test]
    fn rejects_duplicate_keys() {
        let e = FrozenImporter::freeze(&Dup).unwrap_err();
        assert_eq!(e.code, "definition.duplicate_key");
    }
    #[test]
    fn rejects_empty_key() {
        let e = FrozenImporter::freeze(&Empty).unwrap_err();
        assert_eq!(e.code, "definition.empty_key");
    }
    #[test]
    fn accepts_valid_definition() {
        let f = FrozenImporter::freeze(&Ok1).unwrap();
        assert_eq!(f.fields().len(), 2);
    }
}
