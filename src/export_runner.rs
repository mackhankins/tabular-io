use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::csv_export::CsvEncoder;
use crate::export_error::{ExportAbort, ExportOutcome, ExportReport};
use crate::export_source::RowSource;
use crate::exporter::Exporter;
use crate::runner::{Progress, ProgressSnapshot};

pub struct ExportRunner<'a, T> {
    exporter: &'a Exporter<T>,
    source: &'a mut dyn RowSource<T>,
    progress: Option<(&'a dyn Progress, usize)>,
}

impl<'a, T: Send> ExportRunner<'a, T> {
    pub fn new(exporter: &'a Exporter<T>, source: &'a mut dyn RowSource<T>) -> Self {
        ExportRunner { exporter, source, progress: None }
    }

    /// Report cumulative `processed` (rows ENCODED so far) every `chunk_size`
    /// encoded rows and once at the end — including on an aborted return. Only
    /// `processed` is meaningful for export; import-oriented counters stay zero.
    pub fn with_progress(mut self, progress: &'a dyn Progress, chunk_size: usize) -> Self {
        self.progress = Some((progress, chunk_size.max(1)));
        self
    }

    pub async fn run_csv<W>(self, out: &mut W) -> Result<ExportReport, ExportAbort>
    where
        W: AsyncWrite + Unpin + Send + ?Sized,
    {
        // Destructure so the loop borrows `source`/`exporter` without holding the
        // whole (non-Sync) runner across an `.await`. `progress` is a Copy pair of
        // Send+Sync references, safe to hold across awaits.
        let ExportRunner { exporter, source, progress } = self;
        exporter.freeze().map_err(ExportAbort::Definition)?;
        let tick_every = progress.map(|(_, n)| n).unwrap_or(usize::MAX);
        let progress = progress.map(|(p, _)| p);

        let mut enc = CsvEncoder::new(exporter.escapes_csv_formulas());
        let mut total: u64 = 0;
        let mut rows_flushed: u64 = 0;
        let mut bytes: u64 = 0;
        let mut since_tick: usize = 0;

        // Header. A write failure here is still a partial (0-row) report.
        let header = enc
            .encode_header(&exporter.headers())
            .map_err(|e| ExportAbort::Definition(format!("csv header encode failed: {e}")))?;
        if let Err(e) = out.write_all(&header).await {
            report_progress(progress, total).await;
            return Ok(aborted(total, rows_flushed, format!("write failed: {e}")));
        }
        bytes += header.len() as u64;

        loop {
            let page = match source.next_chunk().await {
                Ok(p) => p,
                Err(e) => {
                    report_progress(progress, total).await;
                    return Ok(aborted(total, rows_flushed, e.to_string()));
                }
            };
            if page.is_empty() {
                break;
            }

            // Render each row to an owned ExportRecord and drop the &T borrow
            // BEFORE awaiting the write, so the future stays Send without T: Sync.
            let records: Vec<_> = page.iter().map(|r| exporter.render(r)).collect();
            let page_rows = records.len() as u64;

            let buf = match enc.encode_page(&records) {
                Ok(b) => b,
                // Effectively unreachable: uniform field counts + in-memory UTF-8 encoding. Handled defensively.
                Err(e) => {
                    report_progress(progress, total).await;
                    return Ok(aborted(total, rows_flushed, format!("csv encode failed: {e}")));
                }
            };
            total += page_rows;
            since_tick += page_rows as usize;
            if let Err(e) = out.write_all(&buf).await {
                report_progress(progress, total).await;
                return Ok(aborted(total, rows_flushed, format!("write failed: {e}")));
            }
            rows_flushed += page_rows;
            bytes += buf.len() as u64;

            if since_tick >= tick_every {
                since_tick = 0;
                report_progress(progress, total).await;
            }
        }

        if let Err(e) = out.flush().await {
            // Every page's write_all succeeded, so accepted rows (== total) stand.
            report_progress(progress, total).await;
            return Ok(aborted(total, rows_flushed, format!("flush failed: {e}")));
        }
        report_progress(progress, total).await;

        Ok(ExportReport {
            total,
            rows_flushed,
            bytes_written: Some(bytes),
            outcome: ExportOutcome::Completed,
        })
    }
}

/// Free helper so progress reporting never borrows the (non-Sync) runner across an
/// `.await`. `&dyn Progress` is itself `Send` because `Progress: Send + Sync`.
async fn report_progress(progress: Option<&dyn Progress>, processed: u64) {
    if let Some(p) = progress {
        p.advance(ProgressSnapshot { processed, ..Default::default() }).await;
    }
}

fn aborted(total: u64, rows_flushed: u64, reason: String) -> ExportReport {
    ExportReport {
        total,
        rows_flushed,
        bytes_written: None,
        outcome: ExportOutcome::Aborted { rows_flushed, reason },
    }
}

#[cfg(feature = "xlsx-export")]
impl<'a, T: Send> ExportRunner<'a, T> {
    pub async fn run_xlsx<W>(self, out: &mut W, sheet: &str) -> Result<ExportReport, ExportAbort>
    where
        W: AsyncWrite + Unpin + Send + ?Sized,
    {
        let ExportRunner { exporter, source, progress } = self;
        exporter.freeze().map_err(ExportAbort::Definition)?;

        // XLSX hard limits, checked before touching the source.
        const MAX_COLS: usize = 16_384;
        if exporter.column_count() > MAX_COLS {
            return Err(ExportAbort::Definition(format!(
                "xlsx supports at most {MAX_COLS} columns"
            )));
        }
        // Full sheet-name validation (length, forbidden chars, leading/trailing
        // apostrophes) BEFORE consuming the source — a bad name is a preflight
        // Definition abort, not a late Aborted report.
        rust_xlsxwriter::utility::check_sheet_name(sheet)
            .map_err(|e| ExportAbort::Definition(format!("invalid xlsx sheet name: {e}")))?;

        // spawn_blocking needs a runtime; fail cleanly instead of panicking later.
        if tokio::runtime::Handle::try_current().is_err() {
            return Err(ExportAbort::Execution(
                "run_xlsx requires an active Tokio runtime".to_owned(),
            ));
        }

        let tick_every = progress.map(|(_, n)| n).unwrap_or(usize::MAX);
        let progress = progress.map(|(p, _)| p);

        // Collect + render all records (XLSX is whole-file). Borrows dropped here.
        let headers: Vec<String> = exporter.headers().iter().map(|h| h.to_string()).collect();
        let keys = exporter.column_keys();
        let mut records = Vec::new();
        let mut since_tick = 0usize;
        loop {
            let page = match source.next_chunk().await {
                Ok(p) => p,
                Err(e) => {
                    report_progress(progress, records.len() as u64).await;
                    return Ok(aborted(records.len() as u64, 0, e.to_string()));
                }
            };
            if page.is_empty() {
                break;
            }
            since_tick += page.len();
            records.extend(page.iter().map(|r| exporter.render(r)));
            if since_tick >= tick_every {
                since_tick = 0;
                report_progress(progress, records.len() as u64).await;
            }
        }
        let total = records.len() as u64;

        let sheet_owned = sheet.to_owned();
        let built = tokio::task::spawn_blocking(move || {
            crate::xlsx_export::build_workbook(&headers, &keys, &records, &sheet_owned)
        })
        .await;

        let buf = match built {
            Ok(Ok(buf)) => buf,
            Ok(Err(reason)) => {
                report_progress(progress, total).await;
                return Ok(aborted(total, 0, reason));
            }
            Err(join) => {
                report_progress(progress, total).await;
                return Ok(aborted(total, 0, format!("xlsx task failed: {join}")));
            }
        };

        if let Err(e) = out.write_all(&buf).await {
            report_progress(progress, total).await;
            return Ok(aborted(total, 0, format!("write failed: {e}")));
        }
        if let Err(e) = out.flush().await {
            // write_all(&buf) fully succeeded, so every row is accepted.
            report_progress(progress, total).await;
            return Ok(aborted(total, total, format!("flush failed: {e}")));
        }

        report_progress(progress, total).await;
        Ok(ExportReport {
            total,
            rows_flushed: total,
            bytes_written: Some(buf.len() as u64),
            outcome: ExportOutcome::Completed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_source::SourceError;
    use async_trait::async_trait;

    use std::io;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct User { name: &'static str, age: u32 }

    fn exporter() -> Exporter<User> {
        Exporter::<User>::new()
            .column("name", "Name", |u: &User| u.name.into())
            .column("age", "Age", |u: &User| u.age.into())
    }

    /// Counts pulls so a test can assert the runner stops pulling after a write
    /// failure. `pages` drain front-to-back; empty signals EOF.
    struct CountingSource { pages: Vec<Vec<User>>, calls: usize }
    #[async_trait]
    impl RowSource<User> for CountingSource {
        async fn next_chunk(&mut self) -> Result<Vec<User>, SourceError> {
            self.calls += 1;
            if self.pages.is_empty() { Ok(Vec::new()) } else { Ok(self.pages.remove(0)) }
        }
    }

    struct VecSource { pages: Vec<Vec<User>> }
    #[async_trait]
    impl RowSource<User> for VecSource {
        async fn next_chunk(&mut self) -> Result<Vec<User>, SourceError> {
            if self.pages.is_empty() { Ok(Vec::new()) } else { Ok(self.pages.remove(0)) }
        }
    }

    struct FailAfter { pages: Vec<Vec<User>>, fail_on: usize, calls: usize }
    #[async_trait]
    impl RowSource<User> for FailAfter {
        async fn next_chunk(&mut self) -> Result<Vec<User>, SourceError> {
            self.calls += 1;
            if self.calls > self.fail_on {
                return Err(SourceError::msg("boom"));
            }
            if self.pages.is_empty() { Ok(Vec::new()) } else { Ok(self.pages.remove(0)) }
        }
    }

    /// An AsyncWrite that accepts at most `accept` bytes total (erroring once
    /// exhausted) and optionally fails `poll_flush`. `buf` keeps what it accepted.
    struct FailingWriter { accept: usize, written: usize, fail_flush: bool, buf: Vec<u8> }
    impl FailingWriter {
        fn new(accept: usize, fail_flush: bool) -> Self {
            FailingWriter { accept, written: 0, fail_flush, buf: Vec::new() }
        }
    }
    impl AsyncWrite for FailingWriter {
        fn poll_write(mut self: Pin<&mut Self>, _cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
            let remaining = self.accept.saturating_sub(self.written);
            if remaining == 0 {
                return Poll::Ready(Err(io::Error::other("write fail")));
            }
            let n = data.len().min(remaining);
            self.buf.extend_from_slice(&data[..n]);
            self.written += n;
            Poll::Ready(Ok(n))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            if self.fail_flush {
                Poll::Ready(Err(io::Error::other("flush fail")))
            } else {
                Poll::Ready(Ok(()))
            }
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn two_user_source() -> CountingSource {
        CountingSource { pages: vec![vec![User { name: "Ada", age: 36 }, User { name: "Bo", age: 9 }]], calls: 0 }
    }

    #[tokio::test]
    async fn exports_csv_completed() {
        let exp = exporter();
        let mut src = VecSource {
            pages: vec![vec![User { name: "Ada", age: 36 }, User { name: "Bo", age: 9 }]],
        };
        let mut out: Vec<u8> = Vec::new();
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();

        assert_eq!(String::from_utf8(out).unwrap(), "Name,Age\nAda,36\nBo,9\n");
        assert_eq!(report.outcome, ExportOutcome::Completed);
        assert_eq!(report.total, 2);
        assert_eq!(report.rows_flushed, 2);
    }

    #[tokio::test]
    async fn zero_columns_aborts_before_write() {
        let exp: Exporter<User> = Exporter::new();
        let mut src = VecSource { pages: vec![] };
        let mut out: Vec<u8> = Vec::new();
        let err = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap_err();
        assert!(matches!(err, ExportAbort::Definition(_)));
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn header_only_when_no_records() {
        let exp = exporter();
        let mut src = VecSource { pages: vec![] };
        let mut out: Vec<u8> = Vec::new();
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Name,Age\n");
        assert_eq!(report.rows_flushed, 0);
        assert_eq!(report.outcome, ExportOutcome::Completed);
    }

    #[tokio::test]
    async fn source_failure_mid_run_yields_partial_report() {
        let exp = exporter();
        // page 0 succeeds (1 row), second pull errors.
        let mut src = FailAfter {
            pages: vec![vec![User { name: "Ada", age: 36 }]],
            fail_on: 1,
            calls: 0,
        };
        let mut out: Vec<u8> = Vec::new();
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        match report.outcome {
            ExportOutcome::Aborted { rows_flushed, reason } => {
                assert_eq!(rows_flushed, 1);
                assert!(reason.contains("boom"));
            }
            other => panic!("expected Aborted, got {other:?}"),
        }
        assert_eq!(report.rows_flushed, 1);
    }

    // A Send + !Sync source (Cell is !Sync): proves run_csv's future stays Send
    // without relying on the source being Sync.
    struct NotSyncSource { pages: Vec<Vec<User>>, _calls: std::cell::Cell<usize> }
    #[async_trait]
    impl RowSource<User> for NotSyncSource {
        async fn next_chunk(&mut self) -> Result<Vec<User>, SourceError> {
            self._calls.set(self._calls.get() + 1);
            if self.pages.is_empty() { Ok(Vec::new()) } else { Ok(self.pages.remove(0)) }
        }
    }

    // Compile-time guard: run_csv's future must be Send even for a !Sync source.
    #[allow(dead_code)]
    fn assert_run_csv_future_send() {
        fn is_send<F: Send>(_: F) {}
        let exp = exporter();
        let mut src = NotSyncSource { pages: vec![], _calls: std::cell::Cell::new(0) };
        let mut out: Vec<u8> = Vec::new();
        is_send(async move {
            let _ = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await;
        });
    }

    #[tokio::test]
    async fn header_write_failure_pulls_no_pages() {
        let exp = exporter();
        let mut src = two_user_source();
        let mut out = FailingWriter::new(0, false); // reject even the header
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        assert!(matches!(report.outcome, ExportOutcome::Aborted { rows_flushed: 0, .. }));
        assert_eq!(report.total, 0);
        assert_eq!(src.calls, 0); // never reached the pull loop
        assert!(out.buf.is_empty());
    }

    #[tokio::test]
    async fn mid_page_write_failure_is_partial() {
        let exp = exporter();
        let mut src = two_user_source();
        // Accept the 9-byte header ("Name,Age\n") plus 3 page bytes, then fail.
        let mut out = FailingWriter::new(9 + 3, false);
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        match report.outcome {
            ExportOutcome::Aborted { rows_flushed, .. } => assert_eq!(rows_flushed, 0),
            other => panic!("expected Aborted, got {other:?}"),
        }
        assert_eq!(report.total, 2);          // both rows were encoded
        assert_eq!(report.rows_flushed, 0);   // the page write_all did not complete
        assert_eq!(src.calls, 1);             // only the first page was pulled
        assert_eq!(out.buf, b"Name,Age\nAda"); // header + accepted partial bytes
    }

    #[tokio::test]
    async fn flush_failure_retains_accepted_rows() {
        let exp = exporter();
        let mut src = two_user_source();
        let mut out = FailingWriter::new(usize::MAX, true); // writes ok, flush fails
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        match report.outcome {
            ExportOutcome::Aborted { rows_flushed, reason } => {
                assert_eq!(rows_flushed, 2); // every page write_all succeeded
                assert!(reason.contains("flush"));
            }
            other => panic!("expected Aborted, got {other:?}"),
        }
        assert_eq!(report.rows_flushed, 2);
        assert_eq!(report.total, 2);
    }

    struct Row;

    #[tokio::test]
    async fn escape_csv_formulas_opt_in_prefixes_formula_cell() {
        let exp = Exporter::<Row>::new()
            .column("f", "Formula", |_: &Row| "=1+1".into())
            .escape_csv_formulas(true);
        let mut src: VecSourceRow = VecSourceRow { pages: vec![vec![Row]] };
        let mut out: Vec<u8> = Vec::new();
        let report = ExportRunner::new(&exp, &mut src).run_csv(&mut out).await.unwrap();
        assert_eq!(report.outcome, ExportOutcome::Completed);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("'=1+1"), "expected escaped formula in: {text:?}");

        // Same exporter definition but without the flag emits the field verbatim.
        let exp_off = Exporter::<Row>::new().column("f", "Formula", |_: &Row| "=1+1".into());
        let mut src_off: VecSourceRow = VecSourceRow { pages: vec![vec![Row]] };
        let mut out_off: Vec<u8> = Vec::new();
        ExportRunner::new(&exp_off, &mut src_off).run_csv(&mut out_off).await.unwrap();
        let text_off = String::from_utf8(out_off).unwrap();
        assert!(text_off.contains("=1+1") && !text_off.contains("'=1+1"));
    }

    struct VecSourceRow { pages: Vec<Vec<Row>> }
    #[async_trait]
    impl RowSource<Row> for VecSourceRow {
        async fn next_chunk(&mut self) -> Result<Vec<Row>, SourceError> {
            if self.pages.is_empty() { Ok(Vec::new()) } else { Ok(self.pages.remove(0)) }
        }
    }

    #[cfg(feature = "xlsx-export")]
    mod xlsx {
        use super::*;
        use calamine::{Data, Reader, Xlsx};
        use std::io::Cursor;

        #[tokio::test]
        async fn exports_xlsx_completed() {
            let exp = exporter();
            let mut src = two_user_source();
            let mut out: Vec<u8> = Vec::new();
            let report = ExportRunner::new(&exp, &mut src)
                .run_xlsx(&mut out, "People")
                .await
                .unwrap();
            assert_eq!(report.outcome, ExportOutcome::Completed);
            assert_eq!(report.rows_flushed, 2);

            let mut wb: Xlsx<_> = calamine::open_workbook_from_rs(Cursor::new(out)).unwrap();
            let range = wb.worksheet_range("People").unwrap();
            let rows: Vec<_> = range.rows().map(|r| r.to_vec()).collect();
            assert_eq!(rows[0][0], Data::String("Name".into()));
            assert_eq!(rows[1][0], Data::String("Ada".into()));
            assert_eq!(rows[1][1], Data::Float(36.0));
        }

        #[tokio::test]
        async fn invalid_sheet_name_aborts_before_source() {
            let exp = exporter();
            let mut src = two_user_source();
            let mut out: Vec<u8> = Vec::new();
            let err = ExportRunner::new(&exp, &mut src)
                .run_xlsx(&mut out, "bad/name")
                .await
                .unwrap_err();
            assert!(matches!(err, ExportAbort::Definition(_)));
            assert_eq!(src.calls, 0); // source never consumed
        }

        #[tokio::test]
        async fn write_failure_reports_zero_rows() {
            let exp = exporter();
            let mut src = two_user_source();
            let mut out = FailingWriter::new(10, false); // accept a few bytes, then fail
            let report = ExportRunner::new(&exp, &mut src)
                .run_xlsx(&mut out, "People")
                .await
                .unwrap();
            assert!(matches!(report.outcome, ExportOutcome::Aborted { rows_flushed: 0, .. }));
            assert_eq!(report.rows_flushed, 0);
            assert_eq!(report.total, 2);
        }

        #[tokio::test]
        async fn flush_failure_retains_rows() {
            let exp = exporter();
            let mut src = two_user_source();
            let mut out = FailingWriter::new(usize::MAX, true); // buffer accepted, flush fails
            let report = ExportRunner::new(&exp, &mut src)
                .run_xlsx(&mut out, "People")
                .await
                .unwrap();
            match report.outcome {
                ExportOutcome::Aborted { rows_flushed, reason } => {
                    assert_eq!(rows_flushed, 2);
                    assert!(reason.contains("flush"));
                }
                other => panic!("expected Aborted, got {other:?}"),
            }
            assert_eq!(report.rows_flushed, 2);
        }

        // run_xlsx requires a Tokio runtime; a plain #[test] has none. The preflight
        // returns before any real await suspends, so a poll-once driver resolves it.
        #[test]
        fn no_runtime_is_execution_abort() {
            let exp = exporter();
            let mut src = VecSource { pages: vec![] };
            let mut out: Vec<u8> = Vec::new();
            let res = futures_lite_block(ExportRunner::new(&exp, &mut src).run_xlsx(&mut out, "S"));
            assert!(matches!(res, Err(ExportAbort::Execution(_))));
        }

        // Compile-time guard: run_xlsx's future must be Send with a !Sync source.
        #[allow(dead_code)]
        fn assert_run_xlsx_future_send() {
            fn is_send<F: Send>(_: F) {}
            let exp = exporter();
            let mut src = NotSyncSource { pages: vec![], _calls: std::cell::Cell::new(0) };
            let mut out: Vec<u8> = Vec::new();
            is_send(async move {
                let _ = ExportRunner::new(&exp, &mut src).run_xlsx(&mut out, "S").await;
            });
        }

        fn futures_lite_block<F: std::future::Future>(mut fut: F) -> F::Output {
            use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
            fn noop(_: *const ()) {}
            fn clone(_: *const ()) -> RawWaker { RawWaker::new(std::ptr::null(), &VT) }
            static VT: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
            let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VT)) };
            let mut cx = Context::from_waker(&waker);
            let mut fut = unsafe { std::pin::Pin::new_unchecked(&mut fut) };
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(v) => v,
                Poll::Pending => panic!("run_xlsx suspended without a runtime; expected an immediate Execution abort"),
            }
        }
    }
}
