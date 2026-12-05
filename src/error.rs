use std::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Definition,
    Mapping,
    Coercion,
    Structural,
    Persistence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportError {
    pub stage: Stage,
    pub code: &'static str,
    pub field: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellError {
    pub code: &'static str,
    pub message: String,
}

impl CellError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Promote a cell-level error to a row/field `ImportError` at a given stage.
    pub fn at_field(self, stage: Stage, field: impl Into<String>) -> ImportError {
        ImportError {
            stage,
            code: self.code,
            field: Some(field.into()),
            message: self.message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowErrors {
    pub record: u64,
    pub line: u64,
    pub errors: Vec<ImportError>,
}

#[derive(Debug)]
pub enum SinkError {
    Reject(RowErrors),
    Abort(Box<dyn Error + Send + Sync>),
}

/// A failure that stops the import BEFORE any row is written (a preflight abort).
///
/// A mid-run infrastructure failure is NOT an `ImportAbort`: the runner returns a
/// partial `ImportReport` whose `outcome` is `RunOutcome::Aborted` (carrying the
/// counts committed so far), because some rows may already be persisted.
#[derive(Debug)]
pub enum ImportAbort {
    Definition(ImportError),
    Mapping(Vec<ImportError>),
    Source(String),
    Decoding(ImportError),
    /// A shard was requested with an out-of-range index or a zero count.
    Shard {
        index: usize,
        count: usize,
    },
}

impl std::fmt::Display for ImportAbort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportAbort::Definition(e) => write!(f, "invalid importer definition: {}", e.message),
            ImportAbort::Mapping(es) => write!(f, "column mapping failed ({} errors)", es.len()),
            ImportAbort::Source(m) => write!(f, "source error: {m}"),
            ImportAbort::Decoding(e) => write!(f, "decoding error: {}", e.message),
            ImportAbort::Shard { index, count } => write!(f, "invalid shard {index} of {count}"),
        }
    }
}
impl Error for ImportAbort {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_error_promotes_to_import_error_with_stage_and_field() {
        let cell = CellError::new("email.invalid", "not an email");
        let err = cell.at_field(Stage::Coercion, "email");
        assert_eq!(err.stage, Stage::Coercion);
        assert_eq!(err.code, "email.invalid");
        assert_eq!(err.field.as_deref(), Some("email"));
        assert_eq!(err.message, "not an email");
    }
}
