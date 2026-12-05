# tabular-io

[![crates.io](https://img.shields.io/crates/v/tabular-io.svg)](https://crates.io/crates/tabular-io)
[![docs.rs](https://img.shields.io/docsrs/tabular-io)](https://docs.rs/tabular-io)
[![license](https://img.shields.io/crates/l/tabular-io.svg)](https://github.com/mackhankins/tabular-io/blob/main/LICENSE)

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

## Installation

```toml
[dependencies]
tabular-io = "0.1"
```

## Overview

Implement two things — an `Importer` (what the data should become) and a
`RowSink` (where rows go) — then run a source through an `ImportRunner`:

```rust,ignore
use tabular_io::{ImportField, ImportRunner, Importer};

struct ContactsImporter;

impl Importer for ContactsImporter {
    fn fields(&self) -> Vec<ImportField> {
        // Declare each target field: its key, its coercer, and any rules.
        // See `src/field.rs` and `src/coercer.rs` for the building blocks.
        todo!()
    }
}

// let report = ImportRunner::new(&ContactsImporter, &sink)
//     .with_progress(&progress, 500) // optional: chunked progress callbacks
//     .run_csv(csv_bytes.as_slice(), None)
//     .await?;
//
// XLSX: pick a worksheet (or fall back to the first) and run it:
// let sheet = tabular_io::resolve_sheet(&xlsx_bytes, Some("Contacts"));
// let report = ImportRunner::new(&ContactsImporter, &sink)
//     .run_xlsx(&xlsx_bytes, &sheet, None)
//     .await?;
```

Complete, runnable examples live in the crate's tests — `src/runner.rs` exercises
the full CSV and XLSX pipelines end to end, and each module's `#[cfg(test)]`
block documents its own behavior.

## Status

`0.1.x`. The import pipeline is stable and covered by an extensive test suite;
export support is planned. Sources are currently read fully into memory (the
runner accepts an `AsyncRead`, so streaming is a future refinement).

## License

Licensed under the [MIT License](./LICENSE).
