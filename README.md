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

## Features

- **Sources** — CSV (charset detection + delimiter auto-detection) and XLSX
  (sheet listing and per-sheet reads via `list_sheets` / `parse_sheet` /
  `resolve_sheet`).
- **Declarative fields** — describe the target shape once (`ImportField`,
  `Importer`); the engine maps source columns to fields (`auto_map`,
  `build_map`, header normalization).
- **Typed coercion & validation** — built-in `Coercer`s (`Text`, `Email`, and
  typed `Int`, `Float`, `Bool`, `Date`, `DateTime`) or your own via
  `ImportField::coercer`, plus structural rules (`MinLength`, `MaxLength`,
  `OneOf`, `Pattern`) with per-cell error reporting. Typed cells are read back
  off the row with `row.int(..)`, `row.date(..)`, etc.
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
tabular-io = "0.3"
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

### Typed fields

Coercion is opt-in per field. Freeform columns stay on `.text()` (anything passes
through, trimmed). Declare a typed coercer when you want a value parsed, validated,
and read back typed:

```rust,ignore
use tabular_io::ImportField;

ImportField::make("age").int();                 // i64
ImportField::make("price").float();             // finite f64
ImportField::make("active").bool();             // true/false/1/0, case-insensitive
ImportField::make("signup").date();             // ISO %Y-%m-%d
ImportField::make("born").date_format("%m/%d/%Y");
ImportField::make("seen").datetime();           // ISO %Y-%m-%d %H:%M:%S
```

In the sink, read typed values straight off the row — no re-parsing:

```rust,ignore
let age: Option<i64> = row.int("age");
let signup = row.date("signup");                // Option<NaiveDate>
```

Typed accessors return `None` if the key is absent or the cell is a different type.
Dates/datetimes normalize to ISO internally regardless of input format, so values
round-trip cleanly to export.

> **Mixed XLSX timestamp columns.** A spreadsheet timestamp that lands exactly on
> midnight is rendered date-only, so a single `.datetime()` can't cover a column
> that mixes midnight and non-midnight values (a date-only string can't parse into
> a `NaiveDateTime`). Use a small custom `Coercer` that falls back to midnight:
>
> ```rust,ignore
> use tabular_io::{Cell, CellContext, Coercer, CellError};
> use chrono::{NaiveDate, NaiveDateTime};
>
> struct FlexDateTime;
> impl Coercer for FlexDateTime {
>     fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
>         let s = raw.trim();
>         if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
>             return Ok(Cell::datetime(dt, raw));
>         }
>         if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
>             return Ok(Cell::datetime(d.and_hms_opt(0, 0, 0).unwrap(), raw));
>         }
>         Err(CellError::new("datetime.invalid", "not a date or datetime"))
>     }
> }
> // field: ImportField::make("ts").coercer(std::sync::Arc::new(FlexDateTime))
> ```

## Exporting

The inverse pipeline pulls records from your store and serializes them. Declare an
`Exporter` of columns — each a key, a header, and a closure that reads the value
off your row type — and a `RowSource` that yields pages of records:

```rust,ignore
use async_trait::async_trait;
use tabular_io::{ExportRunner, Exporter, RowSource, SourceError};

struct Contact { name: String, email: String }
struct Contacts(Vec<Contact>);

#[async_trait]
impl RowSource<Contact> for Contacts {
    async fn next_chunk(&mut self) -> Result<Vec<Contact>, SourceError> {
        Ok(std::mem::take(&mut self.0)) // page from your DB here
    }
}

let exporter = Exporter::<Contact>::new()
    .column("name", "Name", |c| c.name.as_str().into())
    .column("email", "Email", |c| c.email.as_str().into());

// CSV streams page-by-page into any AsyncWrite:
let report = ExportRunner::new(&exporter, &mut source).run_csv(&mut out).await?;

// XLSX (default `xlsx-export` feature) builds a workbook off the async executor
// and requires an active Tokio runtime:
let report = ExportRunner::new(&exporter, &mut source).run_xlsx(&mut out, "Contacts").await?;
```

Typed `ExportValue`s map to native XLSX cells (numbers, booleans, dates); CSV
renders them as text. Disable the `xlsx-export` feature for a CSV-only build.

A full runnable version is in `examples/export_contacts.rs` (`cargo run --example
export_contacts`).

### Security: CSV formula injection

By default, `tabular-io` writes CSV fields verbatim; it does **not** prefix or escape values beginning with `=`, `+`, `-`, or `@`. If you export untrusted data as CSV and users open it in a spreadsheet app, such a value can be interpreted as a formula ("CSV injection"). Escaping by default would corrupt legitimate data (negative numbers, phone numbers, strings meant to contain `=`) and break re-import round-tripping, so this stays off unless you opt in.

Call `Exporter::escape_csv_formulas(true)` to turn it on. When enabled, a CSV field (header or data) is prefixed with a leading apostrophe `'` if it starts with a formula trigger (`=`, `+`, `-`, `@`, tab, CR, LF, or their full-width forms) **and** is not a plain number (`^-?\d+(\.\d+)?$`) — so `-5` and `3.14` pass through untouched, while `=cmd` becomes `'=cmd`. The flag only affects CSV output; XLSX string cells are never evaluated as formulas, so `run_xlsx` ignores it.

## Status

`0.3.x`. The import pipeline is stable and covered by an extensive test suite;
CSV and XLSX export now ship (`ExportRunner::run_csv` / `run_xlsx`), also covered
by an extensive test suite.

**Memory & streaming.** The three paths differ in how much they hold in memory:

- *Import* reads and decodes the entire source into memory before coercing. The
  runner accepts an `AsyncRead`, so row-by-row streaming is a planned refinement.
- *CSV export* truly streams — each page from your `RowSource` is written and
  flushed without accumulating the full output.
- *XLSX export* buffers the whole workbook off-thread before writing it, a
  constraint of the underlying writer.

**Typed values.** Both directions carry native typed cells: export via
`ExportValue`, and import via opt-in typed coercers (`Int`, `Float`, `Bool`,
`Date`, `DateTime`) read back with `row.int(..)` / `row.date(..)` / etc. One gap
remains — `ExportValue::UInt` has no import counterpart, so values above
`i64::MAX` don't round-trip through `row.int(..)`. See [ROADMAP.md](./ROADMAP.md)
for the full backlog.

### Migrating from 0.2

`Cell` gained a `value: CellValue` field (the typed value, `CellValue::Text` for
string coercers) and dropped its `Eq` derive (`f64` is not `Eq`). Build cells with
the constructors — `Cell::text(canonical, raw)` or the typed `Cell::int` /
`float` / `bool` / `date` / `datetime` — instead of a struct literal. Code that
destructured `Cell` exhaustively or relied on `Cell: Eq` needs updating.

### Migrating from 0.1

`Upsert::existing` now returns `Vec<bool>` (one flag per input key, positionally
aligned with the `keys` argument) instead of `HashSet<String>`. Port an
implementation by testing each key's existence in the `SELECT` itself and
returning the per-position booleans, rather than returning the matched key
strings for the engine to compare.

## License

Licensed under the [MIT License](./LICENSE).
