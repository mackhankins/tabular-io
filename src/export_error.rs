/// A failure that stops an export BEFORE any bytes are written (preflight).
#[derive(Debug)]
pub enum ExportAbort {
    /// Invalid exporter/format definition (no columns, empty/duplicate keys,
    /// XLSX column count or sheet-name limits).
    Definition(String),
    /// `run_xlsx` was called with no active Tokio runtime to host `spawn_blocking`.
    Execution(String),
}

/// How an export run ended. Unlike import's `RunOutcome`, `rows_flushed` counts
/// rows handed to and accepted by the output in fully-written units; it is NOT a
/// durable-delivery guarantee (a partial write or cancellation can truncate output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOutcome {
    Completed,
    Aborted { rows_flushed: u64, reason: String },
}

/// The result of an export run. `total` = rows pulled and encoded; `rows_flushed`
/// = rows in completely-accepted output units; `bytes_written` is `None` until the
/// output is fully produced (XLSX reports it only at the end).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub total: u64,
    pub rows_flushed: u64,
    pub bytes_written: Option<u64>,
    pub outcome: ExportOutcome,
}

impl std::fmt::Display for ExportAbort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportAbort::Definition(m) => write!(f, "invalid export definition: {m}"),
            ExportAbort::Execution(m) => write!(f, "export execution error: {m}"),
        }
    }
}

impl std::error::Error for ExportAbort {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abort_displays() {
        assert_eq!(
            ExportAbort::Definition("no columns".into()).to_string(),
            "invalid export definition: no columns"
        );
        assert_eq!(
            ExportAbort::Execution("no runtime".into()).to_string(),
            "export execution error: no runtime"
        );
    }

    #[test]
    fn report_constructs() {
        let r = ExportReport {
            total: 3,
            rows_flushed: 3,
            bytes_written: Some(42),
            outcome: ExportOutcome::Completed,
        };
        assert_eq!(r.outcome, ExportOutcome::Completed);
    }
}
