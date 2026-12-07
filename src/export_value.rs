use chrono::{NaiveDate, NaiveDateTime, Timelike};

/// A typed output cell. CSV renders every variant to a string; XLSX uses native
/// typed cells where it can (see `xlsx_export`). `Date`/`DateTime` are normalized
/// to second precision (timezone-naive) at construction so CSV and XLSX agree.
#[derive(Debug, Clone, PartialEq)]
pub enum ExportValue {
    Null,
    Text(String),
    Int(i64),
    UInt(u64),
    Float(f64),
    Bool(bool),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
}

/// 2^53 — the largest magnitude an f64 represents exactly. Integers beyond this
/// are written as text in XLSX to avoid silent precision loss.
#[cfg_attr(not(feature = "xlsx-export"), allow(dead_code))]
pub(crate) const XLSX_INT_EXACT_LIMIT: i128 = 1 << 53;

/// Excel's usable date window. The writer's serial-0 epoch is 1899-12-31 and its
/// chrono conversion does no range check, so we validate here and fall back to
/// ISO text outside this inclusive interval.
#[cfg_attr(not(feature = "xlsx-export"), allow(dead_code))]
pub(crate) fn date_in_xlsx_range(d: &NaiveDate) -> bool {
    let min = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();
    let max = NaiveDate::from_ymd_opt(9999, 12, 31).unwrap();
    *d >= min && *d <= max
}

impl ExportValue {
    /// Render to a CSV field string (quoting is applied later by the csv crate).
    pub fn to_csv_field(&self) -> String {
        match self {
            ExportValue::Null => String::new(),
            ExportValue::Text(s) => s.clone(),
            ExportValue::Int(i) => i.to_string(),
            ExportValue::UInt(u) => u.to_string(),
            ExportValue::Float(f) => {
                if f.is_finite() {
                    f.to_string()
                } else if f.is_nan() {
                    "NaN".to_string()
                } else if *f > 0.0 {
                    "inf".to_string()
                } else {
                    "-inf".to_string()
                }
            }
            ExportValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            ExportValue::Date(d) => d.format("%Y-%m-%d").to_string(),
            ExportValue::DateTime(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        }
    }
}

impl From<&str> for ExportValue {
    fn from(v: &str) -> Self { ExportValue::Text(v.to_owned()) }
}
impl From<String> for ExportValue {
    fn from(v: String) -> Self { ExportValue::Text(v) }
}
impl From<bool> for ExportValue {
    fn from(v: bool) -> Self { ExportValue::Bool(v) }
}
impl From<f32> for ExportValue {
    fn from(v: f32) -> Self { ExportValue::Float(v as f64) }
}
impl From<f64> for ExportValue {
    fn from(v: f64) -> Self { ExportValue::Float(v) }
}
impl From<NaiveDate> for ExportValue {
    fn from(v: NaiveDate) -> Self { ExportValue::Date(v) }
}
impl From<NaiveDateTime> for ExportValue {
    fn from(v: NaiveDateTime) -> Self {
        ExportValue::DateTime(v.with_nanosecond(0).unwrap_or(v))
    }
}
impl<V: Into<ExportValue>> From<Option<V>> for ExportValue {
    fn from(v: Option<V>) -> Self {
        match v {
            Some(inner) => inner.into(),
            None => ExportValue::Null,
        }
    }
}

macro_rules! from_int {
    ($($t:ty),*) => { $(impl From<$t> for ExportValue {
        fn from(v: $t) -> Self { ExportValue::Int(v as i64) }
    })* };
}
macro_rules! from_uint {
    ($($t:ty),*) => { $(impl From<$t> for ExportValue {
        fn from(v: $t) -> Self { ExportValue::UInt(v as u64) }
    })* };
}
from_int!(i8, i16, i32, i64, isize);
from_uint!(u8, u16, u32, u64, usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_impls_classify() {
        assert_eq!(ExportValue::from("hi"), ExportValue::Text("hi".into()));
        assert_eq!(ExportValue::from(7i32), ExportValue::Int(7));
        assert_eq!(ExportValue::from(7u64), ExportValue::UInt(7));
        assert_eq!(ExportValue::from(true), ExportValue::Bool(true));
        let none: Option<&str> = None;
        assert_eq!(ExportValue::from(none), ExportValue::Null);
        assert_eq!(ExportValue::from(Some(3i64)), ExportValue::Int(3));
    }

    #[test]
    fn datetime_truncates_subsecond() {
        let dt = NaiveDate::from_ymd_opt(2020, 1, 2)
            .unwrap()
            .and_hms_milli_opt(3, 4, 5, 678)
            .unwrap();
        let ExportValue::DateTime(stored) = ExportValue::from(dt) else { panic!() };
        assert_eq!(stored.nanosecond(), 0);
    }

    #[test]
    fn csv_rendering() {
        assert_eq!(ExportValue::Null.to_csv_field(), "");
        assert_eq!(ExportValue::Text("a".into()).to_csv_field(), "a");
        assert_eq!(ExportValue::Int(-5).to_csv_field(), "-5");
        assert_eq!(ExportValue::UInt(5).to_csv_field(), "5");
        assert_eq!(ExportValue::Bool(false).to_csv_field(), "false");
        assert_eq!(ExportValue::Float(1.5).to_csv_field(), "1.5");
        assert_eq!(ExportValue::Float(f64::NAN).to_csv_field(), "NaN");
        assert_eq!(ExportValue::Float(f64::INFINITY).to_csv_field(), "inf");
        assert_eq!(ExportValue::Float(f64::NEG_INFINITY).to_csv_field(), "-inf");
        let d = NaiveDate::from_ymd_opt(2020, 1, 2).unwrap();
        assert_eq!(ExportValue::Date(d).to_csv_field(), "2020-01-02");
        let dt = d.and_hms_opt(3, 4, 5).unwrap();
        assert_eq!(ExportValue::DateTime(dt).to_csv_field(), "2020-01-02 03:04:05");
    }

    #[test]
    fn xlsx_date_range_boundaries() {
        assert!(date_in_xlsx_range(&NaiveDate::from_ymd_opt(1900, 1, 1).unwrap()));
        assert!(date_in_xlsx_range(&NaiveDate::from_ymd_opt(9999, 12, 31).unwrap()));
        assert!(!date_in_xlsx_range(&NaiveDate::from_ymd_opt(1899, 12, 31).unwrap()));
    }
}
