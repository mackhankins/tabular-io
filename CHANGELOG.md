# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-12-09

### Added

- Typed import coercers: `Int`, `Float`, `Bool`, `Date`, `DateTime`, with
  `ImportField` builders `.int()`, `.float()`, `.bool()`, `.date()`,
  `.date_format(..)`, `.datetime()`, `.datetime_format(..)`. Dates/datetimes
  accept a configurable chrono format (ISO default) and normalize the canonical
  string to ISO.
- `CellValue` enum and typed `Cell` constructors (`Cell::text`/`int`/`float`/
  `bool`/`date`/`datetime`); the typed constructors derive the canonical string
  from the value.
- `CoercedRow` typed accessors: `row.int(..)`, `row.float(..)`, `row.bool(..)`,
  `row.date(..)`, `row.datetime(..)`, each returning `None` on an absent key or a
  type mismatch.

### Changed

- **Breaking:** `Cell` gained a `value: CellValue` field and dropped its `Eq`
  derive (`f64` is not `Eq`). Construct cells with `Cell::text(..)` or the typed
  constructors rather than a struct literal; code that destructured `Cell`
  exhaustively or required `Cell: Eq` must be updated. See the "Migrating from
  0.2" section of the README.

### Documentation

- README: documented typed fields with examples (including the custom fallback
  `Coercer` for mixed XLSX timestamp columns); corrected the feature list;
  clarified memory/streaming behavior across the three paths; narrowed the
  import/export typing note (`UInt` round-trip gap remains).
- Expanded the crate-level documentation with an import/export overview and the
  `xlsx-export` feature flag.
- Added `ROADMAP.md`.

## [0.2.0] - 2026-12-07

### Added

- Export pipeline: `ExportRunner`, `Exporter` with closure columns, `RowSource`
  pull trait, typed `ExportValue` cells, and `ExportReport` / `ExportOutcome`.
- `ExportRunner::run_csv` streams pages into any `AsyncWrite`.
- `ExportRunner::run_xlsx` behind the default `xlsx-export` feature, offloading
  workbook building to a blocking task with a Tokio-runtime preflight.
- Opt-in CSV formula-injection escaping via `Exporter::escape_csv_formulas`.

### Changed

- **Breaking:** `Upsert::existing` now returns `Vec<bool>` (one flag per input
  key, positionally aligned with `keys`) instead of `HashSet<String>`. See the
  "Migrating from 0.1" section of the README.

## [0.1.1] - 2026-12-05

### Added

- CSV and XLSX sample-data examples.

## [0.1.0] - 2026-12-05

### Added

- Initial release: declarative import engine with CSV and XLSX sources, column
  mapping, typed coercion and validation, match/resolve, and chunked upserts.
