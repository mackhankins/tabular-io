use async_trait::async_trait;
use tabular_io::{ExportRunner, ExportValue, Exporter, RowSource, SourceError};

struct Contact { name: String, email: String }

struct Contacts(Vec<Contact>);

#[async_trait]
impl RowSource<Contact> for Contacts {
    async fn next_chunk(&mut self) -> Result<Vec<Contact>, SourceError> {
        Ok(std::mem::take(&mut self.0))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let exporter = Exporter::<Contact>::new()
        .column("name", "Name", |c| c.name.as_str().into())
        .column("email", "Email", |c| c.email.as_str().into());

    let mut source = Contacts(vec![
        Contact { name: "Ada".into(), email: "ada@example.com".into() },
        Contact { name: "Bo".into(), email: "bo@example.com".into() },
    ]);

    let mut csv: Vec<u8> = Vec::new();
    let report = ExportRunner::new(&exporter, &mut source)
        .run_csv(&mut csv)
        .await?;

    print!("{}", String::from_utf8(csv)?);
    println!("rows_flushed={} outcome={:?}", report.rows_flushed, report.outcome);
    let _ = ExportValue::Null; // referenced for the public re-export
    Ok(())
}
