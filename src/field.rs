use std::sync::Arc;

use crate::coercer::{Bool, Coercer, Date, DateTime, Float, Int};
use crate::rule::StructuralRule;

pub type FieldKey = String;

#[derive(Clone)]
pub enum FieldKind {
    Text,
    Email,
    Custom(Arc<dyn Coercer>),
}

pub struct ImportField {
    pub(crate) key: FieldKey,
    pub(crate) label: Option<String>,
    pub(crate) kind: FieldKind,
    pub(crate) required: bool,
    pub(crate) remappable: bool,
    pub(crate) guesses: Vec<String>,
    pub(crate) rules: Vec<Box<dyn StructuralRule>>,
}

impl ImportField {
    pub fn make(key: impl Into<FieldKey>) -> Self {
        Self {
            key: key.into(),
            label: None,
            kind: FieldKind::Text,
            required: false,
            remappable: true,
            guesses: Vec::new(),
            rules: Vec::new(),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
    pub fn text(mut self) -> Self {
        self.kind = FieldKind::Text;
        self
    }
    pub fn email(mut self) -> Self {
        self.kind = FieldKind::Email;
        self
    }
    /// Coerce this field to an `i64` (see [`Int`]).
    pub fn int(mut self) -> Self {
        self.kind = FieldKind::Custom(Arc::new(Int));
        self
    }
    /// Coerce this field to a finite `f64` (see [`Float`]).
    pub fn float(mut self) -> Self {
        self.kind = FieldKind::Custom(Arc::new(Float));
        self
    }
    /// Coerce this field to a `bool` (see [`Bool`]).
    pub fn bool(mut self) -> Self {
        self.kind = FieldKind::Custom(Arc::new(Bool));
        self
    }
    /// Coerce this field to a `NaiveDate` using the ISO `%Y-%m-%d` format.
    pub fn date(mut self) -> Self {
        self.kind = FieldKind::Custom(Arc::new(Date::new()));
        self
    }
    /// Coerce this field to a `NaiveDate` using a custom chrono format string.
    pub fn date_format(mut self, format: impl Into<String>) -> Self {
        self.kind = FieldKind::Custom(Arc::new(Date::with_format(format)));
        self
    }
    /// Coerce this field to a `NaiveDateTime` using the ISO `%Y-%m-%d %H:%M:%S` format.
    pub fn datetime(mut self) -> Self {
        self.kind = FieldKind::Custom(Arc::new(DateTime::new()));
        self
    }
    /// Coerce this field to a `NaiveDateTime` using a custom chrono format string.
    pub fn datetime_format(mut self, format: impl Into<String>) -> Self {
        self.kind = FieldKind::Custom(Arc::new(DateTime::with_format(format)));
        self
    }
    pub fn coercer(mut self, c: Arc<dyn Coercer>) -> Self {
        self.kind = FieldKind::Custom(c);
        self
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Prohibit remapping: this field must auto-map (by key or a `guess` alias) and
    /// an interactive mapper must present it as fixed, not user-editable.
    pub fn locked(mut self) -> Self {
        self.remappable = false;
        self
    }

    pub fn guess<I, S>(mut self, aliases: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.guesses.extend(aliases.into_iter().map(Into::into));
        self
    }

    pub fn rule(mut self, rule: impl StructuralRule + 'static) -> Self {
        self.rules.push(Box::new(rule));
        self
    }

    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
    pub fn is_required(&self) -> bool {
        self.required
    }
    /// Whether an interactive mapper may let the user remap this field (default true;
    /// false when [`locked`](ImportField::locked) was set).
    pub fn is_remappable(&self) -> bool {
        self.remappable
    }
    pub fn guesses(&self) -> &[String] {
        &self.guesses
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_sets_properties() {
        let f = ImportField::make("email")
            .with_label("Email")
            .email()
            .required()
            .guess(["e-mail", "email address"])
            .rule(crate::rule::MaxLength(255));
        assert_eq!(f.key(), "email");
        assert_eq!(f.label(), Some("Email"));
        assert!(f.is_required());
        assert_eq!(f.guesses(), &["e-mail".to_string(), "email address".to_string()]);
        assert_eq!(f.rules.len(), 1);
        assert!(matches!(f.kind, FieldKind::Email));
    }

    use crate::coercer::{CellContext, CellValue};

    fn run(f: &ImportField, raw: &str) -> CellValue {
        let FieldKind::Custom(c) = &f.kind else {
            panic!("expected a Custom coercer");
        };
        c.coerce(raw, &CellContext { field_key: f.key() }).unwrap().value
    }

    #[test]
    fn typed_builders_install_working_coercers() {
        assert!(matches!(run(&ImportField::make("n").int(), "42"), CellValue::Int(42)));
        assert!(matches!(
            run(&ImportField::make("n").float(), "4.2"),
            CellValue::Float(_)
        ));
        assert!(matches!(
            run(&ImportField::make("n").bool(), "1"),
            CellValue::Bool(true)
        ));
        assert!(matches!(
            run(&ImportField::make("n").date(), "2020-01-02"),
            CellValue::Date(_)
        ));
        assert!(matches!(
            run(&ImportField::make("n").datetime(), "2020-01-02 03:04:05"),
            CellValue::DateTime(_)
        ));
        assert_eq!(
            run(&ImportField::make("n").date_format("%m/%d/%Y"), "01/02/2020"),
            CellValue::Date(chrono::NaiveDate::from_ymd_opt(2020, 1, 2).unwrap())
        );
        assert!(matches!(
            run(
                &ImportField::make("n").datetime_format("%m/%d/%Y %H:%M"),
                "01/02/2020 03:04"
            ),
            CellValue::DateTime(_)
        ));
    }

    #[test]
    fn last_coercer_builder_wins() {
        // A later `.text()` reverts to Text kind.
        assert!(matches!(ImportField::make("n").int().text().kind, FieldKind::Text));
        // A later `.int()` installs the Custom coercer.
        assert!(matches!(
            run(&ImportField::make("n").text().int(), "5"),
            CellValue::Int(5)
        ));
    }
}
