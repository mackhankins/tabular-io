//! Write a two-sheet sample contacts workbook.
//!
//! Run: `cargo run --example sample_workbook -- out.xlsx`

use rust_xlsxwriter::Workbook;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sample-contacts.xlsx".to_string());

    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name("Contacts").unwrap();

    for (col, header) in ["Full Name", "Email"].iter().enumerate() {
        sheet.write_string(0, col as u16, *header).unwrap();
    }

    // Deliberately messy so the demo shows real per-row outcomes.
    let rows = [
        ("Ada Lovelace", "ada@analytical.io"),       // created
        ("Grace Hopper", "grace[at]navy.mil"),       // rejected — email.invalid
        ("", "alan@bletchley.uk"),                   // rejected — name required
        ("Katherine Johnson", "katherine@nasa.gov"), // created
        ("Ada Lovelace", "ada@analytical.io"),       // rejected — duplicate email
    ];
    for (r, (name, email)) in rows.iter().enumerate() {
        let row = r as u32 + 1;
        sheet.write_string(row, 0, *name).unwrap();
        sheet.write_string(row, 1, *email).unwrap();
    }

    workbook.add_worksheet().set_name("Archive (empty)").unwrap();
    workbook.save(&path).unwrap();
    println!("wrote {path}");
}
