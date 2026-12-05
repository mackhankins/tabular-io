use crate::error::CellError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub canonical: String,
    pub raw: String,
}

pub struct CellContext<'a> {
    pub field_key: &'a str,
}

pub trait Coercer: Send + Sync {
    fn coerce(&self, raw: &str, ctx: &CellContext<'_>) -> Result<Cell, CellError>;
}

/// Built-in: trim, passthrough.
pub struct Text;
impl Coercer for Text {
    fn coerce(&self, raw: &str, _ctx: &CellContext<'_>) -> Result<Cell, CellError> {
        Ok(Cell {
            canonical: raw.trim().to_owned(),
            raw: raw.to_owned(),
        })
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
            Ok(Cell {
                canonical: value.to_owned(),
                raw: raw.to_owned(),
            })
        } else {
            Err(CellError::new("email.invalid", "must be a valid email address"))
        }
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
}
