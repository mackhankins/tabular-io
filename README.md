# tabular-io

[![crates.io](https://img.shields.io/crates/v/tabular-io)](https://crates.io/crates/tabular-io)
[![docs.rs](https://img.shields.io/docsrs/tabular-io)](https://docs.rs/tabular-io)
[![license](https://img.shields.io/crates/l/tabular-io)](https://github.com/mackhankins/tabular-io/blob/main/LICENSE)

A framework-agnostic, declarative engine for importing tabular data in Rust.

`tabular-io` reads tabular sources (CSV and XLSX), maps their columns onto the
fields you declare, coerces and validates each cell, optionally matches rows
against existing records, and writes them through a sink you control — in
chunks, with live progress and optional sharding. It has no ORM or web-framework
dependency, so it drops into any application.

> Export support (CSV/XLSX/…) is on the roadmap — the crate is named for tabular
> data in **and** out.

## Features

- **Sources** — CSV (charset detection + delimiter auto-detection) and XLSX
  (sheet listing and per-sheet reads via `list_sheets` / `parse_sheet` /
  `resolve_sheet`).
- **Declarative fields** — describe the target shape once (`ImportField`,
  `Importer`); the engine maps source columns to fields (`auto_map`,
  `build_map`, header normalization).
- **Typed coercion & validation** — pluggable `Coercer`s (`Text`, `Email`, …)
  and structural rules (`MinLength`, `MaxLength`, `OneOf`, `Pattern`, …) with
  per-cell error reporting.
- **Match / resolve / upsert** — declare match keys (`MatchField`), reconcile
  rows against existing records (`Resolve`, `ResolvingSink`), and upsert through
  `UpsertSink`.
- **Chunked execution** — `ImportRunner` streams rows to your `RowSink` in
  chunks, reports progress (`Progress`, `ProgressSnapshot`), and can shard work
  across parallel workers.
- **Structured outcome** — an `ImportReport` with created / updated / failed
  counts and capped per-row diagnostics.

> **Upsert key collation.** When you use `UpsertSink`, created-vs-updated
> classification is correct only when the conflict key's equality matches the
> unique index's collation. On case-insensitive collations (MySQL's default),
> return a normalized key from `conflict_key` — e.g. lowercase an email — so it
> agrees with the index. A driver-aware adapter layer can apply this
> automatically; the agnostic core leaves the choice to you.

## Installation

```toml
[dependencies]
tabular-io = "0.2"
async-trait = "0.1"
```

`async-trait` is needed to implement this crate's async traits (`RowSink`, `Upsert`,
`Resolve`), as in the example below; `tabular-io` does not re-export it.

## Overview

Implement two things — an `Importer` (what the data should become) and a
`RowSink` (where rows go) — then run a source through an `ImportRunner`:

```rust,ignore
use async_trait::async_trait;
use std::sync::Mutex;
use tabular_io::{
    CoercedRow, ImportField, ImportRunner, Importer, RowOutcome, RowSink, SinkError,
};

// 1. Declare the target shape: each field's key, its coercer, and any rules.
struct ContactsImporter;

impl Importer for ContactsImporter {
    fn fields(&self) -> Vec<ImportField> {
        vec![
            ImportField::make("name").text().required(),
            ImportField::make("email").email().required(),
        ]
    }
}

// 2. Decide where rows go. A sink receives coerced, validated rows and returns an
//    outcome per row; `write_chunk` has a default, so a simple sink implements `write`.
#[derive(Default)]
struct CollectingSink {
    saved: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl RowSink for CollectingSink {
    async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
        let name = row.text("name").unwrap_or_default().to_owned();
        let email = row.text("email").unwrap_or_default().to_owned();
        self.saved.lock().unwrap().push((name, email));
        Ok(RowOutcome::Created)
    }
}

// 3. Run a source through the pipeline (inside an async context).
async fn import(csv: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let sink = CollectingSink::default();
    let report = ImportRunner::new(&ContactsImporter, &sink)
        .run_csv(csv, None)
        .await?;

    println!(
        "created={} updated={} failed={}",
        report.created, report.updated, report.failed_count
    );
    Ok(())
}

// XLSX: pick a worksheet (or fall back to the first) and run it instead:
//   let sheet = tabular_io::resolve_sheet(&xlsx_bytes, Some("Contacts"));
//   let report = ImportRunner::new(&ContactsImporter, &sink)
//       .run_xlsx(&xlsx_bytes, &sheet, None)
//       .await?;
```

Complete, runnable examples live in the crate's tests — `src/runner.rs` exercises
the full CSV and XLSX pipelines end to end, and each module's `#[cfg(test)]`
block documents its own behavior.

## Status

`0.2.x`. The import pipeline is stable and covered by an extensive test suite;
export support is planned. Sources are currently read fully into memory (the
runner accepts an `AsyncRead`, so streaming is a future refinement).

### Migrating from 0.1

`Upsert::existing` now returns `Vec<bool>` (one flag per input key, positionally
aligned with the `keys` argument) instead of `HashSet<String>`. Port an
implementation by testing each key's existence in the `SELECT` itself and
returning the per-position booleans, rather than returning the matched key
strings for the engine to compare.

## License

Licensed under the [MIT License](./LICENSE).
