use crate::error::SinkError;
use crate::row::CoercedRow;
use crate::sink::{RowOutcome, RowSink};

/// What a row resolved to: an existing record to update in place, or nothing —
/// meaning a new record should be created.
pub enum Resolution<R> {
    Update(R),
    Create,
}

/// The per-importer matching + persistence seam — the programmable escape hatch
/// above the declarative [`crate::MatchField`] list.
///
/// Write how to find the record a row belongs to in [`resolve`](Resolve::resolve):
/// match by one key, fall back to another, run any query you like (e.g. "match by
/// external id; if none, match by email"). Write how a row becomes a saved record
/// in [`persist`](Resolve::persist): create a new one, or update the matched one.
/// Wrap an implementation in [`ResolvingSink`] to get a [`RowSink`].
///
/// The engine stays database-agnostic: `Record` is your type and all querying /
/// writing happens in your implementation.
#[async_trait::async_trait]
pub trait Resolve: Send + Sync {
    /// The record type this importer targets (e.g. an ORM model).
    type Record: Send;

    /// Find the existing record this row should update, or `Create` for a new one.
    async fn resolve(&self, row: &CoercedRow) -> Result<Resolution<Self::Record>, SinkError>;

    /// Apply the row to a new or matched record and persist it, returning the outcome.
    async fn persist(&self, row: &CoercedRow, resolution: Resolution<Self::Record>) -> Result<RowOutcome, SinkError>;
}

/// Adapts any [`Resolve`] into a [`RowSink`]: resolve the row, then persist it.
pub struct ResolvingSink<R>(pub R);

#[async_trait::async_trait]
impl<R: Resolve> RowSink for ResolvingSink<R> {
    async fn write(&self, row: CoercedRow) -> Result<RowOutcome, SinkError> {
        let resolution = self.0.resolve(&row).await?;
        self.0.persist(&row, resolution).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::ImportField;
    use crate::importer::{FrozenImporter, Importer};
    use crate::row::coerce_record;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    struct Catalogue;
    impl Importer for Catalogue {
        fn fields(&self) -> Vec<ImportField> {
            vec![
                ImportField::make("sku").text(),
                ImportField::make("name").text().required(),
            ]
        }
    }

    fn row(pairs: &[(&str, &str)]) -> CoercedRow {
        let frozen = FrozenImporter::freeze(&Catalogue).unwrap();
        let raw: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        coerce_record(&frozen, 1, 1, &raw).unwrap()
    }

    /// An in-memory store of `(sku, name)` records, standing in for a database.
    #[derive(Default)]
    struct Store {
        items: Mutex<Vec<(String, String)>>,
    }

    /// Custom matching: try the sku first; if the row has none or it doesn't match,
    /// fall back to the name; otherwise create. This is the "match by another id if
    /// the first doesn't exist" cascade written as plain code.
    struct SkuThenName<'a>(&'a Store);

    #[async_trait::async_trait]
    impl Resolve for SkuThenName<'_> {
        type Record = usize; // index of the matched row in the store

        async fn resolve(&self, row: &CoercedRow) -> Result<Resolution<usize>, SinkError> {
            let items = self.0.items.lock().unwrap();
            if let Some(sku) = row.text("sku")
                && let Some(i) = items.iter().position(|(s, _)| s == sku)
            {
                return Ok(Resolution::Update(i));
            }
            if let Some(name) = row.text("name")
                && let Some(i) = items.iter().position(|(_, n)| n == name)
            {
                return Ok(Resolution::Update(i));
            }
            Ok(Resolution::Create)
        }

        async fn persist(&self, row: &CoercedRow, resolution: Resolution<usize>) -> Result<RowOutcome, SinkError> {
            match resolution {
                Resolution::Update(_) => Ok(RowOutcome::Updated),
                Resolution::Create => {
                    self.0.items.lock().unwrap().push((
                        row.text("sku").unwrap_or("").to_owned(),
                        row.text("name").unwrap_or("").to_owned(),
                    ));
                    Ok(RowOutcome::Created)
                }
            }
        }
    }

    #[tokio::test]
    async fn resolver_cascades_sku_then_name_then_creates() {
        let store = Store::default();
        store
            .items
            .lock()
            .unwrap()
            .push(("SKU1".to_string(), "Widget".to_string()));
        let sink = ResolvingSink(SkuThenName(&store));

        // sku present and matches -> update
        assert_eq!(
            sink.write(row(&[("sku", "SKU1"), ("name", "Anything")])).await.unwrap(),
            RowOutcome::Updated
        );
        // no sku -> falls back to a name match -> update
        assert_eq!(
            sink.write(row(&[("sku", ""), ("name", "Widget")])).await.unwrap(),
            RowOutcome::Updated
        );
        // neither matches -> create
        assert_eq!(
            sink.write(row(&[("sku", "SKU2"), ("name", "Gadget")])).await.unwrap(),
            RowOutcome::Created
        );
        assert_eq!(store.items.lock().unwrap().len(), 2);
    }
}
