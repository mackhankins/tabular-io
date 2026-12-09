use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::csv_source::parse_csv;
use crate::encoding::decode;
use crate::error::{ImportAbort, RowErrors};
use crate::importer::{FrozenImporter, Importer};
use crate::mapping::{ColumnMap, auto_map};
use crate::row::{CoercedRow, coerce_record};
use crate::sink::{RowOutcome, RowSink};

/// Cumulative counts reported during a run so a caller can persist live progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProgressSnapshot {
    pub processed: u64,
    pub created: u64,
    pub updated: u64,
    pub skipped: u64,
    pub failed: u64,
}

/// A sink for live progress. [`ImportRunner`] calls `advance` every `chunk_size`
/// rows (and once at the end) with the running totals — e.g. a background job
/// updates its persisted import record so the UI can poll a progress bar.
#[async_trait]
pub trait Progress: Send + Sync {
    async fn advance(&self, snapshot: ProgressSnapshot);
}

/// Stable FNV-1a hash → shard index. Deterministic across processes (unlike
/// `DefaultHasher`), so every worker partitions the same key to the same shard.
fn shard_of(key: &str, shards: usize) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h % shards as u64) as usize
}

fn snapshot(report: &ImportReport) -> ProgressSnapshot {
    ProgressSnapshot {
        processed: report.total,
        created: report.created,
        updated: report.updated,
        skipped: report.skipped,
        failed: report.failed_count,
    }
}

#[derive(Debug)]
pub enum RunOutcome {
    Completed,
    /// The run stopped on an infrastructure failure. `after_record` is the **commit
    /// boundary**: the last record whose write durably committed (0 if the aborting chunk
    /// rolled back). Note the report's `failed_count` still includes every coercion failure
    /// processed before the stop — a bad row is a failure regardless of the sink — so some
    /// counted failures may have records greater than `after_record`.
    Aborted {
        after_record: u64,
        reason: String,
    },
}

#[derive(Debug)]
pub struct ImportReport {
    pub total: u64,
    pub created: u64,
    pub updated: u64,
    pub skipped: u64,
    pub failed_count: u64,
    pub failed: Vec<RowErrors>,
    pub failed_truncated: bool,
    pub outcome: RunOutcome,
}

pub struct ImportRunner<'a> {
    importer: &'a dyn Importer,
    sink: &'a dyn RowSink,
    failed_cap: usize,
    progress: Option<&'a dyn Progress>,
    chunk_size: usize,
    shard: Option<(usize, usize)>,
}

impl<'a> ImportRunner<'a> {
    pub fn new(importer: &'a dyn Importer, sink: &'a dyn RowSink) -> Self {
        Self {
            importer,
            sink,
            failed_cap: 1000,
            progress: None,
            chunk_size: 500,
            shard: None,
        }
    }

    pub fn with_failed_cap(mut self, cap: usize) -> Self {
        self.failed_cap = cap;
        self
    }

    /// Process only the rows belonging to shard `index` of `count` total shards, so
    /// `count` workers can import one file concurrently. Rows are partitioned by a stable
    /// hash of their match key (the importer's first [`crate::MatchField`]), so every row
    /// with the same key lands in the same shard — same-key duplicates still resolve
    /// deterministically and distinct keys never collide on the unique index across
    /// workers. Rows that fail coercion (no key) are all counted by shard 0. Requires the
    /// importer to declare a match field; without one every row falls to shard 0.
    ///
    /// **Precondition:** the sink must reconcile rows *only* on this match key. An importer
    /// whose sink can match a row to an existing record by any *other* identifier — such as
    /// a [`crate::Resolve`] cascade that falls back to a second key — must **not** be
    /// sharded: two rows with different match keys could resolve to the same record on
    /// different workers and race. Single-key upsert sinks are safe; cascade sinks are not.
    ///
    /// `index` must be less than `count`, and `count` must be non-zero; otherwise the run
    /// aborts with [`ImportAbort::Shard`] rather than silently importing nothing.
    pub fn shard(mut self, index: usize, count: usize) -> Self {
        self.shard = Some((index, count));
        self
    }

    /// Report cumulative progress to `progress` every `chunk_size` rows.
    pub fn with_progress(mut self, progress: &'a dyn Progress, chunk_size: usize) -> Self {
        self.progress = Some(progress);
        self.chunk_size = chunk_size.max(1);
        self
    }

    /// Import a CSV source. In-process, sequential async execution.
    pub async fn run_csv<R: AsyncRead + Unpin>(
        &self,
        mut reader: R,
        mapping: Option<ColumnMap>,
    ) -> Result<ImportReport, ImportAbort> {
        let frozen = FrozenImporter::freeze(self.importer).map_err(ImportAbort::Definition)?;

        // Read + decode the whole source (streaming deferred to the large-file milestone).
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| ImportAbort::Source(e.to_string()))?;
        let text = decode(&bytes).map_err(ImportAbort::Decoding)?;
        let data = parse_csv(&text).map_err(ImportAbort::Decoding)?;

        self.run_records(&frozen, &data.headers, &data.records, mapping).await
    }

    /// Import one worksheet of an xlsx workbook. `sheet` selects the worksheet by
    /// name (see [`crate::list_sheets`]). Same mapping/validation/report as CSV.
    pub async fn run_xlsx(
        &self,
        bytes: &[u8],
        sheet: &str,
        mapping: Option<ColumnMap>,
    ) -> Result<ImportReport, ImportAbort> {
        let frozen = FrozenImporter::freeze(self.importer).map_err(ImportAbort::Definition)?;
        let data = crate::xlsx_source::parse_sheet(bytes, sheet).map_err(ImportAbort::Decoding)?;

        self.run_records(&frozen, &data.headers, &data.records, mapping).await
    }

    /// Shared pipeline over already-parsed headers + records: map (preflight),
    /// then coerce → validate → sink each record sequentially.
    async fn run_records(
        &self,
        frozen: &FrozenImporter,
        headers: &[String],
        records: &[crate::csv_source::RawRecord],
        mapping: Option<ColumnMap>,
    ) -> Result<ImportReport, ImportAbort> {
        // A misconfigured shard (index out of range, or zero shards) would silently
        // import nothing — fail loudly instead.
        if let Some((index, count)) = self.shard
            && (count == 0 || index >= count)
        {
            return Err(ImportAbort::Shard { index, count });
        }

        let map = match mapping {
            Some(m) => m,
            None => auto_map(frozen, headers).map_err(ImportAbort::Mapping)?,
        };

        let mut report = ImportReport {
            total: 0,
            created: 0,
            updated: 0,
            skipped: 0,
            failed_count: 0,
            failed: Vec::new(),
            failed_truncated: false,
            outcome: RunOutcome::Completed,
        };

        // Coerced rows are accumulated into chunks and handed to the sink as a batch,
        // so a persistence-backed sink can commit each chunk in one transaction. Rows
        // stay in file order, so match-or-create resolves duplicates deterministically.
        let mut batch: Vec<CoercedRow> = Vec::with_capacity(self.chunk_size);
        let mut batch_records: Vec<u64> = Vec::with_capacity(self.chunk_size);
        let mut last_committed_record: u64 = 0;
        // Processed rows (valid or not) since the last progress report.
        let mut since_progress: usize = 0;

        // The match key used to partition rows across shards (first declared match field).
        let match_key = self.importer.match_fields().first().map(|m| m.key.clone());

        for rec in records {
            // Build the per-key raw map from column indices.
            let mut raw_by_key = std::collections::BTreeMap::new();
            for (key, &idx) in map.iter() {
                if let Some(v) = rec.fields.get(idx) {
                    raw_by_key.insert(key.clone(), v.clone());
                }
            }

            let coerced = coerce_record(frozen, rec.record, rec.line, &raw_by_key);

            // Route by shard before counting, so each row is owned by exactly one shard.
            // A coerced row hashes on its match key (the same value the sink conflicts on);
            // a coercion failure has no key, so shard 0 owns (and counts) it.
            if let Some((index, count)) = self.shard {
                let mine = match (&coerced, &match_key) {
                    (Ok(row), Some(key)) => shard_of(row.text(key).unwrap_or(""), count) == index,
                    _ => index == 0,
                };
                if !mine {
                    continue;
                }
            }

            report.total += 1;
            since_progress += 1;

            match coerced {
                Ok(row) => {
                    batch.push(row);
                    batch_records.push(rec.record);
                }
                Err(errs) => self.record_failure(&mut report, errs),
            }

            if batch.len() >= self.chunk_size {
                let aborted = self
                    .flush(&mut report, &mut batch, &mut batch_records, &mut last_committed_record)
                    .await;
                if aborted {
                    if let Some(progress) = self.progress {
                        progress.advance(snapshot(&report)).await;
                    }
                    return Ok(report);
                }
            }

            // Report progress every `chunk_size` *processed* rows — valid or not — so a
            // file of all-invalid rows still shows the bar advancing, not just at the end.
            if since_progress >= self.chunk_size {
                if let Some(progress) = self.progress {
                    progress.advance(snapshot(&report)).await;
                }
                since_progress = 0;
            }
        }

        // Flush whatever is left in the final (partial) chunk.
        if !batch.is_empty() {
            self.flush(&mut report, &mut batch, &mut batch_records, &mut last_committed_record)
                .await;
        }

        if let Some(progress) = self.progress {
            progress.advance(snapshot(&report)).await;
        }
        Ok(report)
    }

    /// Hand the accumulated batch to the sink, fold its outcomes into the report, and
    /// report whether the run aborted. On abort, rows the sink did not commit are
    /// un-counted from the total and the partial report records the abort boundary.
    /// Returns `true` if the run aborted and should stop.
    async fn flush(
        &self,
        report: &mut ImportReport,
        batch: &mut Vec<CoercedRow>,
        batch_records: &mut Vec<u64>,
        last_committed_record: &mut u64,
    ) -> bool {
        if batch.is_empty() {
            return false;
        }
        let rows = std::mem::take(batch);
        let records = std::mem::take(batch_records);
        let n = rows.len();

        let write = self.sink.write_chunk(rows).await;
        // A well-behaved sink returns one outcome per input row; clamp so a misbehaving one
        // that returns more can never underflow the `n - committed` subtraction below.
        let committed = write.outcomes.len().min(n);

        for (outcome, record) in write.outcomes.into_iter().zip(records.iter()) {
            match outcome {
                Ok(RowOutcome::Created) => report.created += 1,
                Ok(RowOutcome::Updated) => report.updated += 1,
                Ok(RowOutcome::Skipped) => report.skipped += 1,
                Err(errs) => self.record_failure(report, errs),
            }
            *last_committed_record = *record;
        }

        if let Some(error) = write.aborted {
            // Rows past the committed prefix are UNKNOWN / rolled back: not counted.
            report.total -= (n - committed) as u64;
            report.outcome = RunOutcome::Aborted {
                after_record: *last_committed_record,
                reason: error.to_string(),
            };
            return true;
        }
        false
    }

    fn record_failure(&self, report: &mut ImportReport, errs: RowErrors) {
        report.failed_count += 1;
        if report.failed.len() < self.failed_cap {
            report.failed.push(errs);
        } else {
            report.failed_truncated = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SinkError;
    use crate::field::ImportField;
    use crate::importer::Importer;
    use async_trait::async_trait;
    use std::sync::Mutex;

    struct I;
    impl Importer for I {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").text().required().guess(["name"]),
                ImportField::make("email").email().required().guess(["email"]),
            ]
        }
    }

    #[derive(Default)]
    struct CaptureSink {
        rows: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl RowSink for CaptureSink {
        async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
            self.rows.lock().unwrap().push(row.text("email").unwrap().to_owned());
            Ok(RowOutcome::Created)
        }
    }

    #[tokio::test]
    async fn imports_valid_rows_and_collects_rejections() {
        let importer = I;
        let sink = CaptureSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let csv = "name,email\nAnn,a@b.co\nBad,nope\nBob,b@c.co\n";
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        assert_eq!(report.total, 3);
        assert_eq!(report.created, 2);
        assert_eq!(report.failed_count, 1);
        assert_eq!(
            report.total,
            report.created + report.updated + report.skipped + report.failed_count
        );
        assert_eq!(sink.rows.lock().unwrap().len(), 2);
        assert!(matches!(report.outcome, RunOutcome::Completed));
    }

    #[tokio::test]
    async fn unmapped_required_aborts_before_any_write() {
        let importer = I;
        let sink = CaptureSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let err = runner.run_csv("name\nAnn\n".as_bytes(), None).await.unwrap_err();
        assert!(matches!(err, ImportAbort::Mapping(_)));
        assert!(sink.rows.lock().unwrap().is_empty());
    }

    /// Writes the first row, then aborts (simulating an infrastructure failure) on
    /// the second, and stops: no further rows are processed.
    #[derive(Default)]
    struct AbortOnSecondSink {
        seen: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl RowSink for AbortOnSecondSink {
        async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
            let mut seen = self.seen.lock().unwrap();
            if seen.len() == 1 {
                return Err(SinkError::Abort("database is down".into()));
            }
            seen.push(row.text("email").unwrap().to_owned());
            Ok(RowOutcome::Created)
        }
    }

    #[tokio::test]
    async fn sink_abort_returns_partial_report_and_stops() {
        let importer = I;
        let sink = AbortOnSecondSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let csv = "name,email\nAnn,a@b.co\nBob,b@c.co\nCy,c@d.co\n";
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        // Partial counts reflect only committed work: the first row was created,
        // the aborting (second) row is NOT counted, the third is never reached.
        assert_eq!(report.created, 1);
        assert_eq!(report.total, 1);
        assert_eq!(report.failed_count, 0);
        assert_eq!(sink.seen.lock().unwrap().len(), 1);
        // The invariant holds for the partial run too.
        assert_eq!(
            report.total,
            report.created + report.updated + report.skipped + report.failed_count
        );
        // The outcome records the abort boundary + reason (commit of the interrupted
        // row is unknown; `after_record` is the last fully-processed record).
        match report.outcome {
            RunOutcome::Aborted { after_record, reason } => {
                assert_eq!(after_record, 1);
                assert!(reason.contains("database is down"));
            }
            RunOutcome::Completed => panic!("expected Aborted outcome"),
        }
    }

    #[tokio::test]
    async fn failed_diagnostics_are_capped_but_count_is_exact() {
        let importer = I;
        let sink = CaptureSink::default();
        let runner = ImportRunner::new(&importer, &sink).with_failed_cap(1);
        // Three rows that all fail coercion (bad emails) so none reach the sink.
        let csv = "name,email\nA,bad1\nB,bad2\nC,bad3\n";
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        assert_eq!(report.failed_count, 3); // exact count, independent of the cap
        assert_eq!(report.failed.len(), 1); // diagnostics capped at 1
        assert!(report.failed_truncated);
        assert_eq!(report.created, 0);
        assert!(sink.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn imports_rows_from_an_xlsx_sheet() {
        use rust_xlsxwriter::Workbook;

        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("People").unwrap();
        ws.write_string(0, 0, "name").unwrap();
        ws.write_string(0, 1, "email").unwrap();
        ws.write_string(1, 0, "Ann").unwrap();
        ws.write_string(1, 1, "ann@example.io").unwrap();
        ws.write_string(2, 0, "Bad").unwrap();
        ws.write_string(2, 1, "nope").unwrap(); // invalid email -> rejected
        ws.write_string(3, 0, "Bob").unwrap();
        ws.write_string(3, 1, "bob@example.io").unwrap();
        let bytes = wb.save_to_buffer().unwrap();

        let importer = I;
        let sink = CaptureSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let report = runner.run_xlsx(&bytes, "People", None).await.unwrap();

        assert_eq!(report.total, 3);
        assert_eq!(report.created, 2);
        assert_eq!(report.failed_count, 1);
        assert_eq!(sink.rows.lock().unwrap().len(), 2);
    }

    // --- Typed import e2e ---------------------------------------------------

    struct TypedImporter;
    impl Importer for TypedImporter {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").text().required().guess(["name"]),
                ImportField::make("age").int().required().guess(["age"]),
                ImportField::make("price").float().guess(["price"]),
                ImportField::make("active").bool().guess(["active"]),
                ImportField::make("dob").date().guess(["dob"]),
                ImportField::make("seen").datetime().guess(["seen"]),
            ]
        }
    }

    type TypedRow = (i64, f64, bool, chrono::NaiveDate, chrono::NaiveDateTime);

    #[derive(Default)]
    struct TypedSink {
        rows: Mutex<Vec<TypedRow>>,
    }
    #[async_trait]
    impl RowSink for TypedSink {
        async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
            self.rows.lock().unwrap().push((
                row.int("age").unwrap(),
                row.float("price").unwrap(),
                row.bool("active").unwrap(),
                row.date("dob").unwrap(),
                row.datetime("seen").unwrap(),
            ));
            Ok(RowOutcome::Created)
        }
    }

    #[tokio::test]
    async fn csv_typed_fields_round_trip_into_sink() {
        let importer = TypedImporter;
        let sink = TypedSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let csv = "name,age,price,active,dob,seen\n\
                   Ann,42,9.5,true,1981-09-13,2020-01-02 03:04:05\n\
                   Bad,notanumber,9.5,true,1981-09-13,2020-01-02 03:04:05\n";
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        assert_eq!(report.created, 1);
        assert_eq!(report.failed_count, 1); // the non-numeric `age` is rejected
        let rows = sink.rows.lock().unwrap();
        assert_eq!(
            rows[0],
            (
                42,
                9.5,
                true,
                chrono::NaiveDate::from_ymd_opt(1981, 9, 13).unwrap(),
                chrono::NaiveDate::from_ymd_opt(2020, 1, 2)
                    .unwrap()
                    .and_hms_opt(3, 4, 5)
                    .unwrap(),
            )
        );
    }

    #[tokio::test]
    async fn xlsx_native_typed_cells_import_as_typed() {
        use rust_xlsxwriter::{Format, Workbook};

        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("T").unwrap();
        for (c, h) in ["name", "age", "price", "active", "dob", "seen"].iter().enumerate() {
            ws.write_string(0, c as u16, *h).unwrap();
        }
        ws.write_string(1, 0, "Ann").unwrap();
        ws.write_number(1, 1, 42.0).unwrap();
        ws.write_number(1, 2, 9.5).unwrap();
        ws.write_boolean(1, 3, true).unwrap();
        let dfmt = Format::new().set_num_format("yyyy-mm-dd");
        ws.write_with_format(1, 4, &chrono::NaiveDate::from_ymd_opt(1981, 9, 13).unwrap(), &dfmt)
            .unwrap();
        let dtfmt = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
        let seen = chrono::NaiveDate::from_ymd_opt(2020, 1, 2)
            .unwrap()
            .and_hms_opt(3, 4, 5)
            .unwrap();
        ws.write_with_format(1, 5, &seen, &dtfmt).unwrap();
        let bytes = wb.save_to_buffer().unwrap();

        let importer = TypedImporter;
        let sink = TypedSink::default();
        let runner = ImportRunner::new(&importer, &sink);
        let report = runner.run_xlsx(&bytes, "T", None).await.unwrap();

        assert_eq!(report.created, 1);
        let rows = sink.rows.lock().unwrap();
        assert_eq!(
            rows[0],
            (
                42,
                9.5,
                true,
                chrono::NaiveDate::from_ymd_opt(1981, 9, 13).unwrap(),
                seen
            )
        );
    }

    /// A native XLSX midnight timestamp renders date-only, so `.date()` reads it;
    /// and a custom chrono format imports an ISO-8601 `T` string via `.datetime_format`.
    #[tokio::test]
    async fn xlsx_midnight_via_date_and_iso_t_via_datetime_format() {
        use rust_xlsxwriter::{Format, Workbook};

        struct Imp;
        impl Importer for Imp {
            fn fields(&self) -> Vec<ImportField> {
                vec![
                    ImportField::make("d").date().guess(["d"]),
                    ImportField::make("ts")
                        .datetime_format("%Y-%m-%dT%H:%M:%S")
                        .guess(["ts"]),
                ]
            }
        }
        #[derive(Default)]
        struct S {
            got: Mutex<Vec<(chrono::NaiveDate, chrono::NaiveDateTime)>>,
        }
        #[async_trait]
        impl RowSink for S {
            async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
                self.got
                    .lock()
                    .unwrap()
                    .push((row.date("d").unwrap(), row.datetime("ts").unwrap()));
                Ok(RowOutcome::Created)
            }
        }

        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("T").unwrap();
        ws.write_string(0, 0, "d").unwrap();
        ws.write_string(0, 1, "ts").unwrap();
        // Native midnight datetime → calamine renders it date-only.
        let dtfmt = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
        let midnight = chrono::NaiveDate::from_ymd_opt(2020, 1, 2)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        ws.write_with_format(1, 0, &midnight, &dtfmt).unwrap();
        // ISO-8601 'T' string read with a custom datetime format.
        ws.write_string(1, 1, "2020-01-02T03:04:05").unwrap();
        let bytes = wb.save_to_buffer().unwrap();

        let sink = S::default();
        let report = ImportRunner::new(&Imp, &sink)
            .run_xlsx(&bytes, "T", None)
            .await
            .unwrap();

        assert_eq!(report.created, 1);
        let got = sink.got.lock().unwrap();
        let d = chrono::NaiveDate::from_ymd_opt(2020, 1, 2).unwrap();
        assert_eq!(got[0].0, d);
        assert_eq!(got[0].1, d.and_hms_opt(3, 4, 5).unwrap());
    }

    /// The documented escape hatch for a mixed XLSX timestamp column: calamine
    /// renders a midnight timestamp date-only (`YYYY-MM-DD`) and a non-midnight one
    /// as `YYYY-MM-DD HH:MM:SS`. A date-only string cannot parse into a
    /// `NaiveDateTime`, so this custom coercer tries the datetime format, then falls
    /// back to a bare date at midnight.
    struct FlexDateTime;
    impl crate::coercer::Coercer for FlexDateTime {
        fn coerce(
            &self,
            raw: &str,
            _ctx: &crate::coercer::CellContext<'_>,
        ) -> Result<crate::coercer::Cell, crate::error::CellError> {
            let s = raw.trim();
            if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
                return Ok(crate::coercer::Cell::datetime(dt, raw));
            }
            if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
                return Ok(crate::coercer::Cell::datetime(d.and_hms_opt(0, 0, 0).unwrap(), raw));
            }
            Err(crate::error::CellError::new(
                "datetime.invalid",
                "not a date or datetime",
            ))
        }
    }

    struct FlexImporter;
    impl Importer for FlexImporter {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("ts")
                    .coercer(std::sync::Arc::new(FlexDateTime))
                    .guess(["ts"]),
            ]
        }
    }

    #[derive(Default)]
    struct DateTimeSink {
        seen: Mutex<Vec<chrono::NaiveDateTime>>,
    }
    #[async_trait]
    impl RowSink for DateTimeSink {
        async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
            self.seen.lock().unwrap().push(row.datetime("ts").unwrap());
            Ok(RowOutcome::Created)
        }
    }

    #[tokio::test]
    async fn mixed_midnight_timestamp_column_via_fallback_coercer() {
        use rust_xlsxwriter::{Format, Workbook};

        // A worksheet with two *native* timestamps in one column: one non-midnight
        // (calamine renders `YYYY-MM-DD HH:MM:SS`) and one at midnight (calamine
        // renders date-only `YYYY-MM-DD`). The fallback coercer must handle both.
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("T").unwrap();
        ws.write_string(0, 0, "ts").unwrap();
        let dtfmt = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
        let d = chrono::NaiveDate::from_ymd_opt(2020, 1, 2).unwrap();
        ws.write_with_format(1, 0, &d.and_hms_opt(3, 4, 5).unwrap(), &dtfmt)
            .unwrap();
        ws.write_with_format(2, 0, &d.and_hms_opt(0, 0, 0).unwrap(), &dtfmt)
            .unwrap();
        let bytes = wb.save_to_buffer().unwrap();

        let sink = DateTimeSink::default();
        let report = ImportRunner::new(&FlexImporter, &sink)
            .run_xlsx(&bytes, "T", None)
            .await
            .unwrap();

        assert_eq!(report.created, 2);
        let seen = sink.seen.lock().unwrap();
        assert_eq!(seen[0], d.and_hms_opt(3, 4, 5).unwrap());
        assert_eq!(seen[1], d.and_hms_opt(0, 0, 0).unwrap()); // midnight supplied by fallback
    }

    #[derive(Default)]
    struct Recorder {
        snaps: Mutex<Vec<ProgressSnapshot>>,
    }
    #[async_trait]
    impl Progress for Recorder {
        async fn advance(&self, snapshot: ProgressSnapshot) {
            self.snaps.lock().unwrap().push(snapshot);
        }
    }

    struct Keyed;
    impl Importer for Keyed {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").text().required().guess(["name"]),
                ImportField::make("email").email().required().guess(["email"]),
            ]
        }
        fn match_fields(&self) -> Vec<crate::matching::MatchField> {
            vec![crate::matching::MatchField::new(
                "email",
                crate::matching::MatchBehavior::MatchOrCreate,
            )]
        }
    }

    /// Run the same file through every shard and return each shard's captured emails.
    async fn run_sharded(csv: &str, shards: usize) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        for i in 0..shards {
            let sink = CaptureSink::default();
            let runner = ImportRunner::new(&Keyed, &sink).shard(i, shards);
            runner.run_csv(csv.as_bytes(), None).await.unwrap();
            let mut emails = sink.rows.lock().unwrap().clone();
            emails.sort();
            out.push(emails);
        }
        out
    }

    #[tokio::test]
    async fn sharding_partitions_rows_by_match_key_exactly_once() {
        use std::collections::HashSet;
        // "a@x" appears twice; it must land entirely in one shard.
        let csv = "name,email\nA1,a@x.co\nB,b@x.co\nA2,a@x.co\nC,c@x.co\n";
        let shards = run_sharded(csv, 2).await;

        // Union over shards == every written row exactly once (a@x twice).
        let mut all: Vec<String> = shards.iter().flatten().cloned().collect();
        all.sort();
        assert_eq!(all, vec!["a@x.co", "a@x.co", "b@x.co", "c@x.co"]);

        // Distinct keys are disjoint across shards (no key in two shards).
        let s0: HashSet<&String> = shards[0].iter().collect();
        let s1: HashSet<&String> = shards[1].iter().collect();
        assert!(
            s0.is_disjoint(&s1),
            "a key appeared in more than one shard: {s0:?} / {s1:?}"
        );

        // Both "a@x.co" occurrences are in the same shard.
        let a_in_0 = shards[0].iter().filter(|e| *e == "a@x.co").count();
        let a_in_1 = shards[1].iter().filter(|e| *e == "a@x.co").count();
        assert!(
            (a_in_0 == 2 && a_in_1 == 0) || (a_in_0 == 0 && a_in_1 == 2),
            "same key split across shards"
        );
    }

    #[tokio::test]
    async fn sharded_totals_sum_to_the_unsharded_run() {
        let csv = "name,email\nA,a@b.co\nB,b@c.co\nBad,nope\nC,c@d.co\nD,d@e.co\n"; // 1 bad row
        let whole = {
            let sink = CaptureSink::default();
            ImportRunner::new(&Keyed, &sink)
                .run_csv(csv.as_bytes(), None)
                .await
                .unwrap()
        };

        let mut total = 0u64;
        let (mut created, mut failed) = (0u64, 0u64);
        for i in 0..3 {
            let sink = CaptureSink::default();
            let r = ImportRunner::new(&Keyed, &sink)
                .shard(i, 3)
                .run_csv(csv.as_bytes(), None)
                .await
                .unwrap();
            total += r.total;
            created += r.created;
            failed += r.failed_count;
        }
        // Each row is counted by exactly one shard; the bad row is counted once (shard 0).
        assert_eq!(total, whole.total);
        assert_eq!(created, whole.created);
        assert_eq!(
            failed, whole.failed_count,
            "a coercion failure must be counted exactly once"
        );
    }

    #[tokio::test]
    async fn an_out_of_range_or_zero_shard_aborts() {
        let importer = I;
        let sink = CaptureSink::default();
        let csv = "name,email\nA,a@b.co\n";

        // index == count is out of range (valid shards are 0..count).
        let err = ImportRunner::new(&importer, &sink)
            .shard(3, 3)
            .run_csv(csv.as_bytes(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, ImportAbort::Shard { index: 3, count: 3 }));

        // A zero shard count is rejected rather than silently treated as one.
        let err = ImportRunner::new(&importer, &sink)
            .shard(0, 0)
            .run_csv(csv.as_bytes(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, ImportAbort::Shard { count: 0, .. }));
        assert!(sink.rows.lock().unwrap().is_empty());
    }

    /// Misbehaves by returning one more outcome than it was given rows, then aborting —
    /// which would underflow `n - committed` without the clamp in `flush`.
    struct ExtraOutcomesThenAbortSink;
    #[async_trait]
    impl RowSink for ExtraOutcomesThenAbortSink {
        async fn write(&self, _row: CoercedRow) -> Result<RowOutcome, SinkError> {
            Ok(RowOutcome::Created)
        }
        async fn write_chunk(&self, rows: Vec<CoercedRow>) -> crate::sink::ChunkWrite {
            let mut outcomes: Vec<Result<RowOutcome, RowErrors>> =
                rows.iter().map(|_| Ok(RowOutcome::Created)).collect();
            outcomes.push(Ok(RowOutcome::Created)); // one too many
            crate::sink::ChunkWrite {
                outcomes,
                aborted: Some("boom".into()),
            }
        }
    }

    #[tokio::test]
    async fn a_sink_returning_too_many_outcomes_does_not_underflow() {
        let importer = I;
        let sink = ExtraOutcomesThenAbortSink;
        // Must return a partial report, not panic on the `n - committed` subtraction.
        let report = ImportRunner::new(&importer, &sink)
            .run_csv("name,email\nA,a@b.co\nB,b@c.co\n".as_bytes(), None)
            .await
            .unwrap();
        assert!(matches!(report.outcome, RunOutcome::Aborted { .. }));
    }

    #[tokio::test]
    async fn progress_is_reported_in_chunks_and_at_the_end() {
        let importer = I;
        let sink = CaptureSink::default();
        let recorder = Recorder::default();
        let runner = ImportRunner::new(&importer, &sink).with_progress(&recorder, 2);
        let csv = "name,email\nA,a@b.co\nB,b@c.co\nC,c@d.co\n"; // 3 rows
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        let snaps = recorder.snaps.lock().unwrap();
        // One chunk boundary (after row 2) + a final report (after row 3).
        assert!(snaps.len() >= 2);
        assert_eq!(snaps.iter().find(|s| s.processed == 2).map(|s| s.created), Some(2));
        let last = snaps.last().unwrap();
        assert_eq!(last.processed, 3);
        assert_eq!(last.created, report.created);
    }

    #[tokio::test]
    async fn progress_is_reported_even_when_every_row_is_invalid() {
        let importer = I;
        let sink = CaptureSink::default();
        let recorder = Recorder::default();
        let runner = ImportRunner::new(&importer, &sink).with_progress(&recorder, 2);
        // All five rows have invalid emails, so no chunk ever flushes.
        let csv = "name,email\nA,bad1\nB,bad2\nC,bad3\nD,bad4\nE,bad5\n";
        let report = runner.run_csv(csv.as_bytes(), None).await.unwrap();

        assert_eq!(report.failed_count, 5);
        let snaps = recorder.snaps.lock().unwrap();
        // A mid-run tick (every 2 processed rows) must appear, not only the final snapshot.
        assert!(
            snaps.iter().any(|s| s.processed == 2 && s.failed == 2),
            "expected a mid-run progress tick for an all-invalid file: {snaps:?}"
        );
    }
}
