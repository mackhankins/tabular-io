use std::collections::HashSet;

use crate::error::{RowErrors, SinkError};
use crate::row::CoercedRow;
use crate::sink::{ChunkWrite, RowOutcome, RowSink};

/// The fast single-key write path: write a whole chunk as one multi-row
/// `INSERT … ON CONFLICT DO UPDATE` (upsert), skipping the per-row match `SELECT` of the
/// [`crate::Resolve`] cascade. Opt in per importer when matching is a single unique key.
///
/// The engine stays database-agnostic: the conflict key is a plain string you extract,
/// and the two database touchpoints — [`existing`](Upsert::existing) (one
/// `SELECT … WHERE key IN (…)`) and [`upsert`](Upsert::upsert) (the multi-row write) — are
/// yours. [`UpsertSink`] wraps an implementation into a [`RowSink`], handling the
/// dedupe, created-vs-updated accounting, and abort contract.
///
/// The engine decides created-vs-updated from the existence verdict
/// [`existing`](Upsert::existing) returns **positionally** — it never compares keys in
/// Rust — so the database's unique index is the authority on existence across runs.
/// Within a chunk, dedup collapses rows by the exact string [`conflict_key`](Upsert::conflict_key)
/// returns, so that key must be the **canonical** form for your index's collation:
/// on a case-insensitive index (MySQL's default) normalize it — e.g. lowercase an email —
/// or two spellings of one key will both reach the write and collide (a hard error on
/// PostgreSQL, a silent mis-attribution on MySQL). A driver-aware adapter can apply the
/// right canonicalization automatically; the agnostic core leaves it to you.
///
/// ```ignore
/// fn conflict_key(&self, row: &CoercedRow) -> Result<String, SinkError> {
///     // Canonical form: matches a case-insensitive unique index on `email`.
///     Ok(row.text("email").unwrap_or_default().to_lowercase())
/// }
/// ```
#[async_trait::async_trait]
pub trait Upsert: Send + Sync {
    /// The natural key a row conflicts on (the unique column's value). Rejecting records
    /// the row as failed and excludes it from the batch.
    fn conflict_key(&self, row: &CoercedRow) -> Result<String, SinkError>;

    /// For each of these distinct keys, whether it already exists in the store — one
    /// `SELECT key FROM … WHERE key IN (…)`. Return a `Vec<bool>` the **same length** as
    /// `keys`, positionally aligned: `out[i]` is `true` iff `keys[i]` already exists.
    /// The database's unique index — its collation — is the authority; the engine never
    /// compares keys itself, so a case-insensitive index just works.
    ///
    /// Decide existence **inside that query**, under the index's own collation — e.g.
    /// select which of the passed-in `keys` the `IN (…)` matched and map that back to
    /// each key's position. Do not fetch the stored key strings and compare them to
    /// `keys` in Rust (such as `returned.contains(k)`): that comparison is
    /// collation-blind and reintroduces the exact mismatch this signature exists to rule out.
    async fn existing(&self, keys: &[String]) -> Result<Vec<bool>, SinkError>;

    /// Upsert these rows (already deduped to the last occurrence per key, in order) as one
    /// multi-row `INSERT … ON CONFLICT DO UPDATE`. All-or-nothing. A failure is signalled
    /// with [`SinkError::Abort`]; the chunk then persists nothing.
    async fn upsert(&self, rows: &[&CoercedRow]) -> Result<(), SinkError>;
}

/// Adapts any [`Upsert`] into a [`RowSink`] whose `write_chunk` is a batched upsert.
pub struct UpsertSink<U>(pub U);

/// A chunk that persisted nothing, carrying the infrastructure error that stopped it.
fn aborted(e: Box<dyn std::error::Error + Send + Sync>) -> ChunkWrite {
    ChunkWrite {
        outcomes: Vec::new(),
        aborted: Some(e),
    }
}

/// Convert a batch-level [`SinkError`] into an aborted chunk. `existing`/`upsert` are
/// expected to signal failure with `Abort`; a stray `Reject` has no per-row meaning there,
/// so it is treated as an abort (never silently dropped) using `reject_msg`.
fn aborted_from(error: SinkError, reject_msg: &'static str) -> ChunkWrite {
    match error {
        SinkError::Abort(e) => aborted(e),
        SinkError::Reject(_) => aborted(reject_msg.into()),
    }
}

/// The distinct keys among the keyed rows, in first-occurrence order (the `IN (…)` list).
fn distinct_keys(keyed: &[(usize, String)]) -> Vec<String> {
    let mut seen = HashSet::new();
    keyed
        .iter()
        .filter(|(_, k)| seen.insert(k.clone()))
        .map(|(_, k)| k.clone())
        .collect()
}

/// References to the rows to write, one per distinct key, each the row's LAST occurrence
/// (last-writer-wins), ordered by that occurrence's position.
fn dedupe_last<'a>(rows: &'a [CoercedRow], keyed: &[(usize, String)]) -> Vec<&'a CoercedRow> {
    let mut last: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, key) in keyed {
        last.insert(key.as_str(), *i);
    }
    let mut indices: Vec<usize> = last.into_values().collect();
    indices.sort_unstable();
    indices.iter().map(|&i| &rows[i]).collect()
}

#[async_trait::async_trait]
impl<U: Upsert> RowSink for UpsertSink<U> {
    async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
        let mut write = self.write_chunk(vec![row]).await;
        if let Some(e) = write.aborted {
            return Err(SinkError::Abort(e));
        }
        match write.outcomes.pop().expect("one row in, one outcome out") {
            Ok(outcome) => Ok(outcome),
            Err(errs) => Err(SinkError::Reject(errs)),
        }
    }

    async fn write_chunk(&self, rows: Vec<CoercedRow>) -> ChunkWrite {
        // One slot per input row, filled in order; preserving all N slots is what keeps
        // the runner's `total == created + updated + skipped + failed` invariant.
        let mut outcomes: Vec<Option<Result<RowOutcome, RowErrors>>> = (0..rows.len()).map(|_| None).collect();

        // Extract the conflict key for each row. A reject takes the row's slot and drops it
        // from the batch; an abort stops the whole chunk before any database call.
        let mut keyed: Vec<(usize, String)> = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            match self.0.conflict_key(row) {
                Ok(key) => keyed.push((i, key)),
                Err(SinkError::Reject(errs)) => outcomes[i] = Some(Err(errs)),
                Err(SinkError::Abort(e)) => return aborted(e),
            }
        }

        // Nothing keyable: return the rejects without touching the database.
        if keyed.is_empty() {
            return ChunkWrite {
                outcomes: outcomes.into_iter().map(Option::unwrap).collect(),
                aborted: None,
            };
        }

        // Classify against the keys already in the store (one SELECT). The store reports
        // existence positionally — `exists[i]` answers for `distinct[i]`, judged by the
        // database's unique index — so the engine never compares a key it extracted
        // against a key the database spelled, and the index's collation is the sole
        // authority on existence.
        let distinct = distinct_keys(&keyed);
        let exists = match self.0.existing(&distinct).await {
            Ok(v) => v,
            Err(e) => return aborted_from(e, "existing() rejected a batch"),
        };
        if exists.len() != distinct.len() {
            return aborted("existing() returned the wrong number of flags".into());
        }
        let exists_by_key: std::collections::HashMap<&str, bool> =
            distinct.iter().map(|k| k.as_str()).zip(exists).collect();

        // Classify every keyed row in order: a within-chunk repeat updates the first
        // occurrence, so it counts as Updated; otherwise Updated if the key is already in
        // the store, else Created. (Matches the per-row resolver's last-writer-wins.)
        let mut seen: HashSet<&str> = HashSet::new();
        for (i, key) in &keyed {
            let in_store = exists_by_key.get(key.as_str()).copied().unwrap_or(false);
            let outcome = if !seen.insert(key.as_str()) || in_store {
                RowOutcome::Updated
            } else {
                RowOutcome::Created
            };
            outcomes[*i] = Some(Ok(outcome));
        }

        // The write payload is deduped to the LAST occurrence per key (its final value).
        let payload = dedupe_last(&rows, &keyed);
        if let Err(e) = self.0.upsert(&payload).await {
            return aborted_from(e, "upsert() rejected a batch");
        }

        ChunkWrite {
            outcomes: outcomes.into_iter().map(Option::unwrap).collect(),
            aborted: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ImportError, RowErrors, Stage};
    use crate::field::ImportField;
    use crate::importer::{FrozenImporter, Importer};
    use crate::row::coerce_record;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    struct People;
    impl Importer for People {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("name").text().required(),
                ImportField::make("email").email().required(),
            ]
        }
    }

    fn row(name: &str, email: &str) -> CoercedRow {
        let frozen = FrozenImporter::freeze(&People).unwrap();
        let raw: BTreeMap<String, String> = [("name", name), ("email", email)]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        coerce_record(&frozen, 1, 1, &raw).unwrap()
    }

    /// A fake store standing in for the database: emails in `seeded` already "exist", and
    /// `upsert` records what it wrote. It counts its DB calls so tests can assert the
    /// short-circuit path makes none. `reject` emails fail `conflict_key` (un-keyable);
    /// `abort_key` makes `conflict_key` abort; `fail_existing` / `fail_upsert` abort those.
    #[derive(Default)]
    struct FakeStore {
        seeded: HashSet<String>,
        reject: HashSet<String>,
        abort_key: Option<String>,
        fail_existing: bool,
        fail_upsert: bool,
        existing_calls: Mutex<usize>,
        upsert_calls: Mutex<usize>,
        written: Mutex<Vec<(String, String)>>, // (email, name), in the order upsert saw them
    }

    impl FakeStore {
        fn seeded(emails: &[&str]) -> Self {
            Self {
                seeded: emails.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }
        }
    }

    #[async_trait::async_trait]
    impl Upsert for FakeStore {
        fn conflict_key(&self, row: &CoercedRow) -> Result<String, SinkError> {
            let email = row.text("email").unwrap().to_owned();
            if self.abort_key.as_deref() == Some(email.as_str()) {
                return Err(SinkError::Abort("key extraction blew up".into()));
            }
            if self.reject.contains(&email) {
                return Err(SinkError::Reject(RowErrors {
                    record: row.record,
                    line: row.line,
                    errors: vec![ImportError {
                        stage: Stage::Persistence,
                        code: "unkeyable",
                        field: Some("email".into()),
                        message: "no key".into(),
                    }],
                }));
            }
            Ok(email)
        }
        async fn existing(&self, keys: &[String]) -> Result<Vec<bool>, SinkError> {
            *self.existing_calls.lock().unwrap() += 1;
            if self.fail_existing {
                return Err(SinkError::Abort("select failed".into()));
            }
            Ok(keys.iter().map(|k| self.seeded.contains(k)).collect())
        }
        async fn upsert(&self, rows: &[&CoercedRow]) -> Result<(), SinkError> {
            *self.upsert_calls.lock().unwrap() += 1;
            if self.fail_upsert {
                return Err(SinkError::Abort("upsert failed".into()));
            }
            let mut written = self.written.lock().unwrap();
            for r in rows {
                written.push((r.text("email").unwrap().to_owned(), r.text("name").unwrap().to_owned()));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn new_key_creates_existing_key_updates() {
        let sink = UpsertSink(FakeStore::seeded(&["a@x.co"]));
        let write = sink.write_chunk(vec![row("Ann", "a@x.co"), row("Bob", "b@x.co")]).await;

        assert!(write.aborted.is_none());
        assert_eq!(write.outcomes.len(), 2);
        assert_eq!(write.outcomes[0].as_ref().unwrap(), &RowOutcome::Updated); // a@x.co existed
        assert_eq!(write.outcomes[1].as_ref().unwrap(), &RowOutcome::Created); // b@x.co new
        assert_eq!(*sink.0.existing_calls.lock().unwrap(), 1);
        assert_eq!(*sink.0.upsert_calls.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn within_chunk_duplicate_writes_last_value_and_counts_created_then_updated() {
        let sink = UpsertSink(FakeStore::default()); // nothing seeded: a@x.co is new
        let write = sink
            .write_chunk(vec![row("First", "a@x.co"), row("Second", "a@x.co")])
            .await;

        // First occurrence of a new key -> Created; the repeat -> Updated (matches the
        // per-row resolver's last-writer-wins semantics).
        assert_eq!(write.outcomes[0].as_ref().unwrap(), &RowOutcome::Created);
        assert_eq!(write.outcomes[1].as_ref().unwrap(), &RowOutcome::Updated);
        // Only ONE row is written, carrying the LAST occurrence's value.
        let written = sink.0.written.lock().unwrap();
        assert_eq!(&*written, &[("a@x.co".to_string(), "Second".to_string())]);
    }

    #[tokio::test]
    async fn rejected_row_is_slotted_in_order_and_excluded_from_the_batch() {
        let store = FakeStore {
            reject: ["bad@x.co".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink
            .write_chunk(vec![row("Ann", "a@x.co"), row("Bad", "bad@x.co"), row("Bob", "b@x.co")])
            .await;

        assert!(write.aborted.is_none());
        assert_eq!(write.outcomes.len(), 3);
        assert_eq!(write.outcomes[0].as_ref().unwrap(), &RowOutcome::Created);
        assert!(write.outcomes[1].is_err()); // the un-keyable row, in its original slot
        assert_eq!(write.outcomes[2].as_ref().unwrap(), &RowOutcome::Created);
        // Only the two keyable rows were written.
        assert_eq!(sink.0.written.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn all_rejected_chunk_short_circuits_with_no_db_calls() {
        let store = FakeStore {
            reject: ["a@x.co".to_string(), "b@x.co".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink.write_chunk(vec![row("Ann", "a@x.co"), row("Bob", "b@x.co")]).await;

        assert!(write.aborted.is_none());
        assert_eq!(write.outcomes.len(), 2);
        assert!(write.outcomes.iter().all(|o| o.is_err()));
        assert_eq!(*sink.0.existing_calls.lock().unwrap(), 0);
        assert_eq!(*sink.0.upsert_calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn conflict_key_abort_aborts_the_chunk_before_any_db_call() {
        let store = FakeStore {
            abort_key: Some("boom@x.co".to_string()),
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink
            .write_chunk(vec![row("Ann", "a@x.co"), row("Boom", "boom@x.co")])
            .await;

        assert!(write.aborted.is_some());
        assert!(write.outcomes.is_empty());
        assert_eq!(*sink.0.existing_calls.lock().unwrap(), 0);
        assert_eq!(*sink.0.upsert_calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn existing_abort_aborts_the_chunk_without_upserting() {
        let store = FakeStore {
            fail_existing: true,
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink.write_chunk(vec![row("Ann", "a@x.co")]).await;

        assert!(write.aborted.is_some());
        assert!(write.outcomes.is_empty());
        assert_eq!(*sink.0.upsert_calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn upsert_abort_aborts_the_chunk() {
        let store = FakeStore {
            fail_upsert: true,
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink.write_chunk(vec![row("Ann", "a@x.co")]).await;

        assert!(write.aborted.is_some());
        assert!(write.outcomes.is_empty());
    }

    #[tokio::test]
    async fn single_write_delegates_created_updated_reject_and_abort() {
        // Created
        let sink = UpsertSink(FakeStore::default());
        assert_eq!(sink.write(row("Ann", "a@x.co")).await.unwrap(), RowOutcome::Created);

        // Updated
        let sink = UpsertSink(FakeStore::seeded(&["a@x.co"]));
        assert_eq!(sink.write(row("Ann", "a@x.co")).await.unwrap(), RowOutcome::Updated);

        // Reject
        let sink = UpsertSink(FakeStore {
            reject: ["a@x.co".to_string()].into_iter().collect(),
            ..Default::default()
        });
        assert!(matches!(
            sink.write(row("Ann", "a@x.co")).await,
            Err(SinkError::Reject(_))
        ));

        // Abort
        let sink = UpsertSink(FakeStore {
            fail_upsert: true,
            ..Default::default()
        });
        assert!(matches!(
            sink.write(row("Ann", "a@x.co")).await,
            Err(SinkError::Abort(_))
        ));
    }

    /// A store whose unique index is case-insensitive (like MySQL's default collation):
    /// it judges existence case-insensitively and may hold a different spelling
    /// (`Foo@X.com`) than the canonical key the engine extracts (`foo@x.com`). Its
    /// `conflict_key` returns that canonical (lowercased) form, honoring the Upsert
    /// contract. Proves classification follows the store's positional verdict, not a Rust
    /// compare of the engine's key against the store's spelling.
    #[derive(Default)]
    struct CiStore {
        seeded: HashSet<String>, // stored in the DB's own (possibly mixed-case) spelling
        written: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl Upsert for CiStore {
        fn conflict_key(&self, row: &CoercedRow) -> Result<String, SinkError> {
            Ok(row.text("email").unwrap().to_lowercase()) // canonical form
        }
        async fn existing(&self, keys: &[String]) -> Result<Vec<bool>, SinkError> {
            // Case-insensitive match, like a CI collation: stored "Foo@X.com" satisfies
            // query "foo@x.com". The store — not a Rust `==` — decides existence.
            Ok(keys
                .iter()
                .map(|k| self.seeded.iter().any(|s| s.eq_ignore_ascii_case(k)))
                .collect())
        }
        async fn upsert(&self, rows: &[&CoercedRow]) -> Result<(), SinkError> {
            let mut w = self.written.lock().unwrap();
            for r in rows {
                w.push(r.text("email").unwrap().to_lowercase());
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn case_differing_incoming_key_classifies_updated_not_created() {
        // The store holds "Foo@X.com"; the incoming row canonicalizes to the lowercase
        // "foo@x.com" — a DIFFERENT spelling. The store judges existence case-insensitively
        // (CI collation) and says it exists, so the engine's positional verdict => Updated.
        // The old `existing.contains(key)` compared the canonical "foo@x.com" against the
        // stored spelling "Foo@X.com" and would have wrongly classified it Created.
        let store = CiStore {
            seeded: ["Foo@X.com".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let sink = UpsertSink(store);
        let write = sink.write_chunk(vec![row("Foo", "FOO@x.com")]).await;

        assert!(write.aborted.is_none());
        assert_eq!(write.outcomes[0].as_ref().unwrap(), &RowOutcome::Updated);
        assert_eq!(&*sink.0.written.lock().unwrap(), &["foo@x.com".to_string()]);
    }

    #[tokio::test]
    async fn case_differing_within_chunk_dupes_dedupe_to_one_write() {
        // "Foo@x.com" and "foo@x.com" canonicalize to the same key, so they are ONE
        // distinct key: first Created, repeat Updated, a single row written.
        let sink = UpsertSink(CiStore::default()); // nothing seeded
        let write = sink
            .write_chunk(vec![row("First", "Foo@x.com"), row("Second", "foo@x.com")])
            .await;

        assert!(write.aborted.is_none());
        assert_eq!(write.outcomes[0].as_ref().unwrap(), &RowOutcome::Created);
        assert_eq!(write.outcomes[1].as_ref().unwrap(), &RowOutcome::Updated);
        assert_eq!(sink.0.written.lock().unwrap().len(), 1);
    }

    /// A store that violates the positional contract by returning too few flags.
    struct ShortStore;

    #[async_trait::async_trait]
    impl Upsert for ShortStore {
        fn conflict_key(&self, row: &CoercedRow) -> Result<String, SinkError> {
            Ok(row.text("email").unwrap().to_owned())
        }
        async fn existing(&self, _keys: &[String]) -> Result<Vec<bool>, SinkError> {
            Ok(Vec::new()) // wrong length: fewer flags than distinct keys
        }
        async fn upsert(&self, _rows: &[&CoercedRow]) -> Result<(), SinkError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn wrong_sized_existing_result_aborts_the_chunk() {
        let sink = UpsertSink(ShortStore);
        let write = sink.write_chunk(vec![row("Ann", "a@x.co")]).await;

        assert!(write.aborted.is_some());
        assert!(write.outcomes.is_empty());
    }
}
