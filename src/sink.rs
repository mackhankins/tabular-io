use async_trait::async_trait;

use crate::error::{RowErrors, SinkError};
use crate::row::CoercedRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowOutcome {
    Created,
    Updated,
    Skipped,
}

/// The durable result of writing one chunk of rows.
///
/// `outcomes` holds one entry per row, in order, for the rows the sink **durably
/// committed** — `Ok(outcome)` for a written row, `Err(errors)` for one the sink
/// rejected (bad data) but kept processing past. On a clean chunk this covers every
/// row. If the chunk aborted on an infrastructure failure, `aborted` is set and
/// `outcomes` covers only the rows committed before the failure (for a transactional
/// sink that rolls the whole chunk back, that is none).
pub struct ChunkWrite {
    pub outcomes: Vec<Result<RowOutcome, RowErrors>>,
    pub aborted: Option<Box<dyn std::error::Error + Send + Sync>>,
}

#[async_trait]
pub trait RowSink: Send + Sync {
    /// Write a single row. This is the simple seam every sink must implement.
    async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError>;

    /// Write a chunk of rows, in order. The default processes them one at a time via
    /// [`write`](RowSink::write) with no surrounding transaction: a reject is recorded
    /// and skipped; an abort stops the chunk, leaving earlier rows committed. A
    /// persistence-backed sink can override this to commit the whole chunk in one
    /// database transaction (far fewer commits — the big throughput win), in which
    /// case an abort rolls the entire chunk back and `outcomes` comes back empty.
    ///
    /// Rows are always processed in order, so match-or-create still resolves
    /// same-key duplicates deterministically (last occurrence wins).
    async fn write_chunk(&self, rows: Vec<CoercedRow>) -> ChunkWrite {
        let mut outcomes = Vec::with_capacity(rows.len());
        for row in rows {
            match self.write(row).await {
                Ok(outcome) => outcomes.push(Ok(outcome)),
                Err(SinkError::Reject(errs)) => outcomes.push(Err(errs)),
                Err(SinkError::Abort(e)) => {
                    return ChunkWrite {
                        outcomes,
                        aborted: Some(e),
                    };
                }
            }
        }
        ChunkWrite {
            outcomes,
            aborted: None,
        }
    }
}
