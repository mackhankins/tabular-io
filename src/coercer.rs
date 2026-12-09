use chrono::{NaiveDate, NaiveDateTime, Timelike};

use crate::error::CellError;

/// A typed value a coercer may attach to a cell. `Text` means "no typed value —
/// `canonical` is the value". For every other variant, `canonical` is that
/// value's normalized rendering; the typed [`Cell`] constructors guarantee it.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Text,
    Int(i64),
    Float(f64),
    Bool(bool),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub canonical: String,
    pub raw: String,
    pub value: CellValue,
}

impl Cell {
    /// A text-valued cell: `canonical` is the value and `value` is [`CellValue::Text`].
    pub fn text(canonical: impl Into<String>, raw: impl Into<String>) -> Self {
        Self {
            canonical: canonical.into(),
            raw: raw.into(),
            value: CellValue::Text,
        }
    }

    /// An integer cell; `canonical` is the decimal rendering of `v`.
    pub fn int(v: i64, raw: impl Into<String>) -> Self {
        Self {
            canonical: v.to_string(),
            raw: raw.into(),
            value: CellValue::Int(v),
        }
    }

    /// A float cell; `canonical` is `v`'s rendering.
    ///
    /// Requires a **finite** `v`: passing `NaN`/`±inf` is a usage error and trips
    /// a `debug_assert!`. The built-in [`Float`] coercer rejects non-finite input
    /// before constructing a cell, so it never violates this.
    pub fn float(v: f64, raw: impl Into<String>) -> Self {
        debug_assert!(v.is_finite(), "Cell::float requires a finite value, got {v}");
        Self {
            canonical: v.to_string(),
            raw: raw.into(),
            value: CellValue::Float(v),
        }
    }

    /// A boolean cell; `canonical` is `"true"`/`"false"`.
    pub fn bool(v: bool, raw: impl Into<String>) -> Self {
        Self {
            canonical: if v { "true" } else { "false" }.to_owned(),
            raw: raw.into(),
            value: CellValue::Bool(v),
        }
    }

    /// A date cell; `canonical` is ISO `%Y-%m-%d`.
    pub fn date(v: NaiveDate, raw: impl Into<String>) -> Self {
        Self {
            canonical: v.format("%Y-%m-%d").to_string(),
            raw: raw.into(),
            value: CellValue::Date(v),
        }
    }

    /// A datetime cell; the value is truncated to whole-second precision and
    /// `canonical` is ISO `%Y-%m-%d %H:%M:%S`.
    pub fn datetime(v: NaiveDateTime, raw: impl Into<String>) -> Self {
        let v = v.with_nanosecond(0).unwrap_or(v);
        Self {
            canonical: v.format("%Y-%m-%d %H:%M:%S").to_string(),
            raw: raw.into(),
            value: CellValue::DateTime(v),
        }
    }
}

pub struct CellContext<'a> {
    pub field_key: &'a str,
}

/// Turns a raw source string into a [`Cell`].
///
/// **Contract for custom coercers:** if you attach a non-[`CellValue::Text`]
/// value, `canonical` must be that value's normalized rendering — the two must
/// not disagree, since structural rules read `canonical` while typed accessors
/// read `value`. The simplest way to honor this is to build the cell with a
/// typed constructor ([`Cell::int`], [`Cell::date`], …), which derives the
/// canonical for you. Preserve the original (untrimmed) input as `raw`.
///
/// **Empty input:** inside the pipeline, an empty-after-trim source value is
/// treated as *absent* and a coercer is never called for it. A coercer invoked
/// directly with an empty or whitespace-only string parses it like any other
/// input (the built-in typed coercers reject it as `*.invalid`).
pub trait Coercer: Send + Sync {
    fn coerce(&self, raw: &str, ctx: &CellContext<'_>) -> Result<Cell, CellError>;
}

/// Built-in: trim, passthrough.
pub struct Text;
impl Coercer for Text {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        Ok(Cell::text(raw.trim(), raw))
    }
}

/// Built-in: trim, then a minimal structural email check (one `@`, non-empty sides, a dot in the domain).
/// Normalization is trim-only — NEVER lowercase without a product policy.
pub struct Email;
impl Coercer for Email {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        let value = raw.trim();
        let valid = match value.split_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && !domain.contains('@')
                    && domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
            }
            None => false,
        };
        if valid {
            Ok(Cell::text(value, raw))
        } else {
            Err(CellError::new("email.invalid", "must be a valid email address"))
        }
    }
}

/// Built-in: trim, parse as an `i64` (rejects non-integers and out-of-range values).
pub struct Int;
impl Coercer for Int {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        raw.trim()
            .parse::<i64>()
            .map(|v| Cell::int(v, raw))
            .map_err(|_| CellError::new("int.invalid", "must be a whole number"))
    }
}

/// Built-in: trim, parse as a **finite** `f64` (rejects `NaN`/`±inf`, including
/// values that overflow to infinity such as `1e999`).
pub struct Float;
impl Coercer for Float {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        match raw.trim().parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(Cell::float(v, raw)),
            _ => Err(CellError::new("float.invalid", "must be a finite number")),
        }
    }
}

/// Built-in: trim, accept exactly `true`/`false`/`1`/`0`, case-insensitively.
pub struct Bool;
impl Coercer for Bool {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        let v = match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return Err(CellError::new("bool.invalid", "must be true, false, 1, or 0")),
        };
        Ok(Cell::bool(v, raw))
    }
}

/// Built-in: trim, parse a `NaiveDate` with the configured chrono format
/// (default ISO `%Y-%m-%d`). Canonical is normalized to ISO regardless of input
/// format. A format that cannot parse the cell yields `date.invalid` naming the
/// expected format (the format string is the caller's responsibility, like
/// [`Pattern`](crate::rule::Pattern)'s regex).
pub struct Date {
    format: String,
}
impl Date {
    pub fn new() -> Self {
        Self {
            format: "%Y-%m-%d".to_owned(),
        }
    }
    pub fn with_format(format: impl Into<String>) -> Self {
        Self { format: format.into() }
    }
}
impl Default for Date {
    fn default() -> Self {
        Self::new()
    }
}
impl Coercer for Date {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        NaiveDate::parse_from_str(raw.trim(), &self.format)
            .map(|v| Cell::date(v, raw))
            .map_err(|_| {
                CellError::new(
                    "date.invalid",
                    format!("does not match date format \"{}\"", self.format),
                )
            })
    }
}

/// Built-in: trim, parse a `NaiveDateTime` with the configured chrono format
/// (default ISO `%Y-%m-%d %H:%M:%S`). The stored value is truncated to whole
/// seconds and the canonical is normalized to ISO. Any timezone offset in the
/// format is discarded (naive semantics, matching export). Sub-second and
/// leap-second components are normalized away by the whole-second truncation —
/// they are not preserved.
pub struct DateTime {
    format: String,
}
impl DateTime {
    pub fn new() -> Self {
        Self {
            format: "%Y-%m-%d %H:%M:%S".to_owned(),
        }
    }
    pub fn with_format(format: impl Into<String>) -> Self {
        Self { format: format.into() }
    }
}
impl Default for DateTime {
    fn default() -> Self {
        Self::new()
    }
}
impl Coercer for DateTime {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        NaiveDateTime::parse_from_str(raw.trim(), &self.format)
            .map(|v| Cell::datetime(v, raw))
            .map_err(|_| {
                CellError::new(
                    "datetime.invalid",
                    format!("does not match datetime format \"{}\"", self.format),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> CellContext<'static> {
        CellContext { field_key: "f" }
    }

    #[test]
    fn text_trims_and_passes_through() {
        let cell = Text.coerce("  hi  ", &ctx()).unwrap();
        assert_eq!(cell.canonical, "hi");
        assert_eq!(cell.raw, "  hi  ");
    }

    #[test]
    fn email_accepts_valid_and_trims() {
        let cell = Email.coerce(" a@b.co ", &ctx()).unwrap();
        assert_eq!(cell.canonical, "a@b.co");
    }

    #[test]
    fn email_rejects_without_at() {
        let err = Email.coerce("nope", &ctx()).unwrap_err();
        assert_eq!(err.code, "email.invalid");
    }

    #[test]
    fn email_rejects_multiple_at_signs() {
        let err = Email.coerce("a@b@c.co", &ctx()).unwrap_err();
        assert_eq!(err.code, "email.invalid");
    }

    #[test]
    fn typed_constructors_derive_canonical_and_preserve_raw() {
        use chrono::Timelike;

        let c = Cell::int(7, " 7 ");
        assert_eq!(c.canonical, "7");
        assert_eq!(c.raw, " 7 ");
        assert!(matches!(c.value, CellValue::Int(7)));

        assert_eq!(Cell::float(2.5, "2.5").canonical, "2.5");
        assert!(matches!(Cell::float(2.5, "x").value, CellValue::Float(_)));

        assert_eq!(Cell::bool(true, "T").canonical, "true");
        assert_eq!(Cell::bool(false, "0").canonical, "false");

        let d = NaiveDate::from_ymd_opt(1981, 9, 13).unwrap();
        assert_eq!(Cell::date(d, "09/13/1981").canonical, "1981-09-13");
        assert!(matches!(Cell::date(d, "x").value, CellValue::Date(_)));

        let dt = d.and_hms_milli_opt(3, 4, 5, 678).unwrap();
        let c = Cell::datetime(dt, "x");
        assert_eq!(c.canonical, "1981-09-13 03:04:05");
        let CellValue::DateTime(stored) = c.value else { panic!() };
        assert_eq!(stored.nanosecond(), 0, "sub-second truncated");
    }

    // Finite precondition is only enforced when debug assertions are on; under
    // `cargo test --release` `debug_assert!` compiles out, so this test is skipped.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic]
    fn float_constructor_rejects_non_finite_in_debug() {
        let _ = Cell::float(f64::NAN, "x");
    }

    #[test]
    fn int_coercer_parses_and_rejects() {
        assert_eq!(Int.coerce(" 7 ", &ctx()).unwrap().value, CellValue::Int(7));
        assert_eq!(Int.coerce("-5", &ctx()).unwrap().canonical, "-5");
        for bad in ["abc", "3.14", "9999999999999999999999", ""] {
            assert_eq!(Int.coerce(bad, &ctx()).unwrap_err().code, "int.invalid", "{bad}");
        }
    }

    #[test]
    fn float_coercer_parses_finite_and_rejects_non_finite() {
        assert_eq!(Float.coerce("2.5", &ctx()).unwrap().value, CellValue::Float(2.5));
        assert!(matches!(
            Float.coerce("1e3", &ctx()).unwrap().value,
            CellValue::Float(_)
        ));
        assert_eq!(Float.coerce("-5", &ctx()).unwrap().canonical, "-5");
        for bad in ["inf", "-inf", "NaN", "1e999", "abc", ""] {
            assert_eq!(Float.coerce(bad, &ctx()).unwrap_err().code, "float.invalid", "{bad}");
        }
    }

    #[test]
    fn bool_coercer_accepts_fixed_set_case_insensitively() {
        for t in ["true", "TRUE", "True", "1"] {
            assert_eq!(Bool.coerce(t, &ctx()).unwrap().value, CellValue::Bool(true), "{t}");
        }
        for f in ["false", "False", "0"] {
            assert_eq!(Bool.coerce(f, &ctx()).unwrap().value, CellValue::Bool(false), "{f}");
        }
        for bad in ["yes", "no", "2", "1.0", ""] {
            assert_eq!(Bool.coerce(bad, &ctx()).unwrap_err().code, "bool.invalid", "{bad}");
        }
        assert_eq!(Bool.coerce("1", &ctx()).unwrap().canonical, "true");
    }

    #[test]
    fn date_coercer_iso_default_and_custom_format() {
        let c = Date::new().coerce("1981-09-13", &ctx()).unwrap();
        assert_eq!(c.value, CellValue::Date(NaiveDate::from_ymd_opt(1981, 9, 13).unwrap()));
        // Custom format normalizes to ISO canonical.
        let c = Date::with_format("%m/%d/%Y").coerce("09/13/1981", &ctx()).unwrap();
        assert_eq!(c.canonical, "1981-09-13");
        // Invalid calendar date is rejected.
        assert_eq!(
            Date::new().coerce("2021-02-30", &ctx()).unwrap_err().code,
            "date.invalid"
        );
        // Error message names the expected format.
        let err = Date::with_format("%m/%d/%Y").coerce("nope", &ctx()).unwrap_err();
        assert_eq!(err.code, "date.invalid");
        assert!(err.message.contains("%m/%d/%Y"), "message: {}", err.message);
    }

    #[test]
    fn datetime_coercer_truncates_subsecond() {
        use chrono::Timelike;
        let c = DateTime::new().coerce("2020-01-02 03:04:05", &ctx()).unwrap();
        assert_eq!(c.canonical, "2020-01-02 03:04:05");
        let c = DateTime::with_format("%Y-%m-%d %H:%M:%S%.f")
            .coerce("2020-01-02 03:04:05.678", &ctx())
            .unwrap();
        let CellValue::DateTime(stored) = c.value else { panic!() };
        assert_eq!(stored.nanosecond(), 0);
        assert_eq!(c.canonical, "2020-01-02 03:04:05");
        assert_eq!(
            DateTime::new().coerce("nope", &ctx()).unwrap_err().code,
            "datetime.invalid"
        );
    }

    #[test]
    fn normalization_invariant_value_roundtrips_through_canonical() {
        // For every typed cell, parsing `canonical` under the default ISO format
        // yields the stored `value` (§3.1).
        let c = Int.coerce("7", &ctx()).unwrap();
        assert_eq!(CellValue::Int(c.canonical.parse::<i64>().unwrap()), c.value);

        let c = Float.coerce("2.5", &ctx()).unwrap();
        assert_eq!(CellValue::Float(c.canonical.parse::<f64>().unwrap()), c.value);

        let c = Bool.coerce("1", &ctx()).unwrap();
        assert_eq!(Bool.coerce(&c.canonical, &ctx()).unwrap().value, c.value);

        let c = Date::with_format("%m/%d/%Y").coerce("09/13/1981", &ctx()).unwrap();
        assert_eq!(
            CellValue::Date(NaiveDate::parse_from_str(&c.canonical, "%Y-%m-%d").unwrap()),
            c.value
        );

        let c = DateTime::with_format("%Y-%m-%d %H:%M:%S%.f")
            .coerce("2020-01-02 03:04:05.678", &ctx())
            .unwrap();
        assert_eq!(
            CellValue::DateTime(NaiveDateTime::parse_from_str(&c.canonical, "%Y-%m-%d %H:%M:%S").unwrap()),
            c.value
        );
    }

    #[test]
    fn datetime_discards_timezone_offset() {
        let c = DateTime::with_format("%Y-%m-%d %H:%M:%S%z")
            .coerce("2020-01-02 03:04:05+0500", &ctx())
            .unwrap();
        // The offset is dropped; the stored naive wall-clock is the parsed time.
        assert_eq!(c.canonical, "2020-01-02 03:04:05");
        assert_eq!(
            c.value,
            CellValue::DateTime(
                NaiveDate::from_ymd_opt(2020, 1, 2)
                    .unwrap()
                    .and_hms_opt(3, 4, 5)
                    .unwrap()
            )
        );
    }

    #[test]
    fn typed_coercers_reject_empty_and_whitespace_when_called_directly() {
        for raw in ["", "   "] {
            assert_eq!(Int.coerce(raw, &ctx()).unwrap_err().code, "int.invalid");
            assert_eq!(Float.coerce(raw, &ctx()).unwrap_err().code, "float.invalid");
            assert_eq!(Bool.coerce(raw, &ctx()).unwrap_err().code, "bool.invalid");
            assert_eq!(Date::new().coerce(raw, &ctx()).unwrap_err().code, "date.invalid");
            assert_eq!(
                DateTime::new().coerce(raw, &ctx()).unwrap_err().code,
                "datetime.invalid"
            );
        }
    }

    #[test]
    fn datetime_error_message_names_format() {
        let err = DateTime::with_format("%Y/%m/%d %H:%M")
            .coerce("nope", &ctx())
            .unwrap_err();
        assert_eq!(err.code, "datetime.invalid");
        assert!(err.message.contains("%Y/%m/%d %H:%M"), "message: {}", err.message);
    }

    #[test]
    fn malformed_format_strings_degrade_to_per_cell_invalid() {
        // A malformed/unsupported format string is the caller's responsibility; it
        // must degrade to the uniform per-cell `*.invalid` (never a panic) and name
        // the configured format in the message.
        let err = Date::with_format("%Q").coerce("2020-01-02", &ctx()).unwrap_err();
        assert_eq!(err.code, "date.invalid");
        assert!(err.message.contains("%Q"), "message: {}", err.message);

        let err = DateTime::with_format("%Q")
            .coerce("2020-01-02 03:04:05", &ctx())
            .unwrap_err();
        assert_eq!(err.code, "datetime.invalid");
        assert!(err.message.contains("%Q"), "message: {}", err.message);
    }
}
