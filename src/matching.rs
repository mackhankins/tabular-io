use crate::field::FieldKey;

/// How a row should be reconciled with existing records when its match field(s)
/// identify one. The engine carries this declaration; a [`crate::RowSink`] (which
/// owns database access) acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchBehavior {
    /// Update an existing record if matched; a row with no match is rejected.
    MatchOnly,
    /// Update an existing record if matched; otherwise create a new one.
    MatchOrCreate,
    /// Always create a new record (never match).
    Create,
}

/// Declares a field used to identify an existing record (e.g. `email`) and how to
/// behave when a match is found.
#[derive(Debug, Clone)]
pub struct MatchField {
    pub key: FieldKey,
    pub behavior: MatchBehavior,
}

impl MatchField {
    pub fn new(key: impl Into<FieldKey>, behavior: MatchBehavior) -> Self {
        Self {
            key: key.into(),
            behavior,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::ImportField;
    use crate::importer::Importer;

    struct Plain;
    impl Importer for Plain {
        fn fields(&self) -> Vec<ImportField> {
            vec![ImportField::make("email").email().required()]
        }
    }

    struct Matched;
    impl Importer for Matched {
        fn fields(&self) -> Vec<ImportField> {
            vec![ImportField::make("email").email().required()]
        }
        fn match_fields(&self) -> Vec<MatchField> {
            vec![MatchField::new("email", MatchBehavior::MatchOrCreate)]
        }
    }

    #[test]
    fn importers_default_to_no_matching() {
        assert!(Plain.match_fields().is_empty());
    }

    #[test]
    fn importers_can_declare_a_match_field() {
        let m = Matched.match_fields();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].key, "email");
        assert_eq!(m[0].behavior, MatchBehavior::MatchOrCreate);
    }
}
