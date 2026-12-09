# Roadmap

Planned and under-consideration work for `tabular-io`. This is a statement of
intent, not a commitment to dates or ordering. Items are grouped by theme and
roughly ordered by leverage within each group.

## Import

- **`UInt` coercer.** `ExportValue::UInt` has no import counterpart, so values in
  `(i64::MAX, u64::MAX]` cannot round-trip through `row.int(..)`. (Typed `Int`,
  `Float`, `Bool`, `Date`, and `DateTime` coercers shipped in 0.3.0.)
- **`Decimal` support.** Arbitrary-precision decimal coercion and export value
  for money and other exact-fidelity columns.
- **Subsecond / timezone-aware datetimes.** Current datetimes are naive and
  truncated to second precision on export.
- **Streaming import.** Stop reading the entire source into memory
  (`src/runner.rs`); stream CSV and XLSX row-by-row. The runner already accepts
  an `AsyncRead`, so the public surface is ready for this.

## Validation

- **Numeric range rules** (min/max value), building on typed coercers.
- **Cross-field and conditional rules** (required-together, require-if), beyond
  the current per-cell `MinLength` / `MaxLength` / `OneOf` / `Pattern`.

## Export

- **True XLSX streaming.** Export XLSX currently buffers the whole workbook
  off-thread, a constraint of the underlying writer.
- **Fallible extractors.** Allow a column's value closure to return an error
  rather than requiring an infallible read off the row type.
- **Export-side sharding.** Import already shards across parallel workers;
  export does not.
- **Round-trip re-emit.** First-class support for reading a source and writing
  it back out with transformations.

## Formats

- **Additional sources / sinks:** JSON, TSV, Parquet.
- **ODS and legacy `.xls` sources.** The underlying `calamine` dependency
  supports both; only XLSX is currently wired up.

## Formatting

- **Custom number / date formats** for export cells.
- **Auto-format detection** on import — try a set of common date/number layouts
  rather than requiring an explicit format. Deliberately deferred: ambiguous
  layouts (e.g. `01/02/2020`) risk silently wrong values, so the built-ins stay
  explicit for now.

---

For current status and what already ships, see [README.md](./README.md).
