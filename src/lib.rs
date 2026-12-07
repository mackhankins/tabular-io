//! `tabular-io` — a framework-agnostic, declarative engine for importing tabular
//! data (CSV & XLSX): column mapping, typed coercion, validation, match/resolve,
//! and chunked upserts. See the [README](https://github.com/mackhankins/tabular-io)
//! for an overview; `runner` has end-to-end examples in its tests.

pub mod error;
pub use error::{CellError, ImportAbort, ImportError, RowErrors, SinkError, Stage};

pub mod coercer;
pub use coercer::{Cell, CellContext, Coercer, Email, Text};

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
