use crate::coercer::{Cell, CellContext};
use crate::error::CellError;

pub trait StructuralRule: Send + Sync {
    fn code(&self) -> &'static str;
    fn check(&self, cell: &Cell, ctx: &CellContext<'_>) -> Result<(), CellError>;
}

pub struct MaxLength(pub usize);
impl StructuralRule for MaxLength {
    fn code(&self) -> &'static str {
        "max_length"
    }
    fn check(&self, cell: &Cell, _ctx: &CellContext<'_>) -> Result<(), CellError> {
        if cell.canonical.chars().count() > self.0 {
            Err(CellError::new(
                self.code(),
                format!("must be at most {} characters", self.0),
            ))
        } else {
            Ok(())
        }
    }
}

pub struct MinLength(pub usize);
impl StructuralRule for MinLength {
    fn code(&self) -> &'static str {
        "min_length"
    }
    fn check(&self, cell: &Cell, _ctx: &CellContext<'_>) -> Result<(), CellError> {
        if cell.canonical.chars().count() < self.0 {
            Err(CellError::new(
                self.code(),
                format!("must be at least {} characters", self.0),
            ))
        } else {
            Ok(())
        }
    }
}

pub struct Pattern(pub regex::Regex);
impl StructuralRule for Pattern {
    fn code(&self) -> &'static str {
        "pattern"
    }
    fn check(&self, cell: &Cell, _ctx: &CellContext<'_>) -> Result<(), CellError> {
        if self.0.is_match(&cell.canonical) {
            Ok(())
        } else {
            Err(CellError::new(self.code(), "has an invalid format"))
        }
    }
}

pub struct OneOf(pub Vec<String>);
impl StructuralRule for OneOf {
    fn code(&self) -> &'static str {
        "one_of"
    }
    fn check(&self, cell: &Cell, _ctx: &CellContext<'_>) -> Result<(), CellError> {
        if self.0.iter().any(|v| v == &cell.canonical) {
            Ok(())
        } else {
            Err(CellError::new(self.code(), "is not an allowed value"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coercer::{Cell, CellContext};

    fn cell(s: &str) -> Cell {
        Cell {
            canonical: s.into(),
            raw: s.into(),
        }
    }
    fn ctx() -> CellContext<'static> {
        CellContext { field_key: "f" }
    }

    #[test]
    fn max_length_rejects_too_long() {
        let r = MaxLength(3);
        assert!(r.check(&cell("abcd"), &ctx()).is_err());
        assert!(r.check(&cell("abc"), &ctx()).is_ok());
    }

    #[test]
    fn one_of_rejects_unknown() {
        let r = OneOf(vec!["a".into(), "b".into()]);
        assert!(r.check(&cell("c"), &ctx()).is_err());
        assert!(r.check(&cell("b"), &ctx()).is_ok());
    }

    #[test]
    fn pattern_matches() {
        let r = Pattern(regex::Regex::new(r"^\d+$").unwrap());
        assert!(r.check(&cell("123"), &ctx()).is_ok());
        assert!(r.check(&cell("12a"), &ctx()).is_err());
    }
}
