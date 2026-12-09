//! `tabular-io` — a framework-agnostic, declarative engine for moving tabular
//! data (CSV & XLSX) in and out of your application.
//!
//! # Import
//!
//! Column mapping, typed coercion, validation, match/resolve, and chunked
//! upserts. Declare an [`Importer`] (the target shape) and a [`RowSink`] (where
//! rows go), then drive a source through an [`ImportRunner`]. Built-in coercers
//! are [`Text`], [`Email`], and the typed [`Int`], [`Float`], [`Bool`], [`Date`],
//! and [`DateTime`] (read back off the row with [`CoercedRow::int`],
//! [`CoercedRow::date`], etc.); supply your own via [`ImportField::coercer`].
//! Structural rules are [`MinLength`], [`MaxLength`], [`OneOf`], and [`Pattern`].
//!
//! # Export
//!
//! The inverse pipeline. Declare an [`Exporter`] of columns and a [`RowSource`]
//! that pages records, then serialize through an [`ExportRunner`]
//! ([`ExportRunner::run_csv`] / [`ExportRunner::run_xlsx`]). Typed
//! [`ExportValue`]s map to native XLSX cells; CSV renders them as text.
//!
//! # Feature flags
//!
//! - `xlsx-export` *(default)* — enables [`ExportRunner::run_xlsx`]; pulls in
//!   `rust_xlsxwriter` and `tokio/rt`. Disable it for a CSV-only export build.
//!
//! # Memory
//!
//! Import reads the whole source into memory before coercing; CSV export truly
//! streams page-by-page; XLSX export buffers the full workbook. See the
//! [README](https://github.com/mackhankins/tabular-io) and `ROADMAP.md` for
//! status and planned work. The `runner` module's tests are runnable
//! end-to-end examples.

pub mod error;
pub use error::{CellError, ImportAbort, ImportError, RowErrors, SinkError, Stage};

pub mod coercer;
pub use coercer::{Bool, Cell, CellContext, CellValue, Coercer, Date, DateTime, Email, Float, Int, Text};

pub mod rule;
pub use rule::{MaxLength, MinLength, OneOf, Pattern, StructuralRule};

pub mod field;
pub use field::{FieldKey, FieldKind, ImportField};

pub mod matching;
pub use matching::{MatchBehavior, MatchField};

pub mod importer;
pub use importer::{FrozenImporter, Importer};

pub mod row;
pub use row::{CoercedRow, coerce_record};

pub mod mapping;
pub use mapping::{ColumnMap, auto_map, build_map, normalize_header};

pub mod encoding;
pub use encoding::decode;

pub mod csv_source;
pub use csv_source::{CsvData, RawRecord, parse_csv, parse_csv_with};

pub mod xlsx_source;
pub use xlsx_source::{SheetData, list_sheets, parse_sheet, resolve_sheet};

pub mod runner;
pub mod sink;
pub use runner::{ImportReport, ImportRunner, Progress, ProgressSnapshot, RunOutcome};
pub use sink::{ChunkWrite, RowOutcome, RowSink};

pub mod resolve;
pub use resolve::{Resolution, Resolve, ResolvingSink};

pub mod upsert;
pub use upsert::{Upsert, UpsertSink};

pub mod export_value;
pub use export_value::ExportValue;

pub mod exporter;
pub use exporter::{ExportColumn, Exporter};

pub mod export_source;
pub use export_source::{RowSource, SourceError};

pub mod export_error;
pub use export_error::{ExportAbort, ExportOutcome, ExportReport};

mod csv_export;

#[cfg(feature = "xlsx-export")]
mod xlsx_export;

pub mod export_runner;
pub use export_runner::ExportRunner;
