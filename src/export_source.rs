use async_trait::async_trait;

/// A page producer. The runner pulls one page per call and never accumulates
/// pages (CSV path); an empty `Vec` signals end-of-stream.
#[async_trait]
pub trait RowSource<T>: Send {
    async fn next_chunk(&mut self) -> Result<Vec<T>, SourceError>;
}

/// An opaque failure pulling records from the caller's store.
#[derive(Debug)]
pub struct SourceError(pub Box<dyn std::error::Error + Send + Sync>);

impl SourceError {
    pub fn msg(message: impl Into<String>) -> Self {
        SourceError(message.into().into())
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vec-backed source that yields `page` rows per call until drained.
    struct VecSource {
        rows: Vec<i32>,
        page: usize,
    }

    #[async_trait]
    impl RowSource<i32> for VecSource {
        async fn next_chunk(&mut self) -> Result<Vec<i32>, SourceError> {
            if self.rows.is_empty() {
                return Ok(Vec::new());
            }
            let take = self.page.min(self.rows.len());
            Ok(self.rows.drain(..take).collect())
        }
    }

    #[tokio::test]
    async fn paginates_then_signals_eof() {
        let mut s = VecSource { rows: vec![1, 2, 3], page: 2 };
        assert_eq!(s.next_chunk().await.unwrap(), vec![1, 2]);
        assert_eq!(s.next_chunk().await.unwrap(), vec![3]);
        assert_eq!(s.next_chunk().await.unwrap(), Vec::<i32>::new());
    }

    #[test]
    fn source_error_displays() {
        let e = SourceError::msg("db down");
        assert_eq!(e.to_string(), "db down");
    }
}
