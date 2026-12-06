# Upsert collation correctness (Tier 1) + docs overhaul — design

**Date:** 2026-12-06
**Status:** approved, pre-implementation
**Scope:** `src/upsert.rs` (behavior + public trait), `README.md`, doc comments. No new `examples/`, no new dependencies.

## Background

`UpsertSink` classifies each row Created-vs-Updated by asking the store which keys
already exist, then comparing those keys in Rust (`existing.contains(key)`,
`src/upsert.rs:129`). `existing()` gets its answer from `SELECT … WHERE key IN (…)`,
which matches under the **database's** collation. On MySQL's default case-insensitive
collations the two notions of equality diverge, producing two silent faults:

1. **Cross-run miscount** — the SELECT matches a stored `foo@x.com` for an incoming
   `Foo@x.com`, but the Rust `contains("Foo@x.com")` is `false` → classified Created
   while `ON DUPLICATE KEY UPDATE` actually updates.
2. **Within-chunk dedup** — `distinct_keys` / `dedupe_last` (`src/upsert.rs:59-78`) key
   on Rust `String` equality, so `Foo@x.com` and `foo@x.com` both survive into the write
   payload and collide on the CI unique index (loud error on Postgres, silent
   wrong-attribution on MySQL).

Full analysis: scratchpad `upsert-conflict-key` (proj 35, #356).

## Goal

Remove Rust key-equality from the existence decision so the database's collation is the
sole authority, and state the one irreducible contract (canonical conflict key) plainly.
Separately, replace the stubbed README example with real, readable shapes.

## Part 1 — Tier 1 code change (`src/upsert.rs`)

### Option 1: store decides existence positionally

Change the `Upsert::existing` signature:

```rust
// before
async fn existing(&self, keys: &[String]) -> Result<HashSet<String>, SinkError>;
// after
async fn existing(&self, keys: &[String]) -> Result<Vec<bool>, SinkError>;
```

**Contract:** `out` has the same length as `keys`; `out[i]` is `true` iff `keys[i]`
already exists in the store, as the database's unique index judges it. The engine
indexes the result by position and never compares an engine-extracted key against a
DB-returned key, so the store's SELECT (and thus its collation) is the only authority on
existence.

Rejected alternative: `HashSet<usize>` of existing indices — equivalent but sparser.
`Vec<bool>` chosen because a same-length-aligned vector is hardest to misalign and reads
obviously at the call site.

### Classification loop rewrite (`upsert.rs:117-135`)

```rust
let distinct = distinct_keys(&keyed);
let exists = match self.0.existing(&distinct).await {
    Ok(v) => v,
    Err(e) => return aborted_from(e, "existing() rejected a batch"),
};
// Contract guard: a mis-sized result is a store bug, not a per-row outcome → abort.
if exists.len() != distinct.len() {
    return aborted("existing() returned the wrong number of flags".into());
}
let exists_by_key: std::collections::HashMap<&str, bool> =
    distinct.iter().map(|k| k.as_str()).zip(exists.iter().copied()).collect();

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
```

The `exists_by_key` map compares engine strings to engine strings (both drawn from the
same `distinct` list), so it is internally self-consistent regardless of collation — the
only cross-boundary comparison (engine key vs DB spelling) is gone.

### Option 2: within-chunk dedup — contract, no code change

`distinct_keys` / `dedupe_last` already key on the string `conflict_key` returns. The fix
is to require `conflict_key` to return the **canonical** form (matching the index's
collation); the existing dedup then collapses `Foo@x.com` / `foo@x.com` to one write
automatically. This is documented, not coded.

### Tests

Update `FakeStore::existing` to return `Vec<bool>` aligned to `keys` (map each key to
`self.seeded.contains(key)`), and update any assertions that depend on the old return
shape. Existing test cases (new-key/existing-key, within-chunk duplicate, rejects,
aborts, single-write) stay semantically identical and must still pass.

### Versioning

Breaking change to a public trait. On `0.1.x` this is a `0.2.0` bump per Cargo semver.
Flag it; do not bump `Cargo.toml` without maintainer confirmation.

## Part 2 — Docs

1. **README "Overview"** — replace the `todo!()` + fully-commented-out run block with a
   complete, readable `rust,ignore` snippet: a concrete `ContactsImporter::fields()`
   (name text required, email email required), a minimal real `RowSink` impl, and the
   awaited `ImportRunner::new(...).run_csv(...)` → `ImportReport`. Nothing stubbed.
2. **`Upsert` trait docs** (`src/upsert.rs:7-34`) — rewrite the equality paragraph into a
   crisp canonicalization contract; update `existing`'s doc to the new positional
   contract; add a short `impl Upsert` sketch whose `conflict_key` lowercases the email
   for a CI index, so the upsert shapes are visible.
3. **Collation caveat** — one plain statement in the README and on the trait:
   *classification is correct only when the conflict key's Rust equality matches the
   unique index's collation; on case-insensitive collations (MySQL default) normalize the
   key in `conflict_key`.* Reference a generic "driver-aware adapter" as the future
   zero-config path; do not name internal/consumer projects.

## Out of scope

Tier 2 driver-aware adapter implementation; new `examples/` binaries; SQLite or any new
dependency; the punctus-side `chunk_size` follow-up.

## Success criteria

- `cargo test` passes with the new `Vec<bool>` contract.
- No remaining Rust comparison between an engine key and a DB-returned key in the
  classification path.
- README overview compiles in the reader's head as real usage (no `todo!()`, no fully
  commented-out block).
- The canonicalization contract and collation caveat appear on both the trait and the
  README.
