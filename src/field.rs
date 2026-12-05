use std::sync::Arc;

use crate::coercer::Coercer;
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
}
