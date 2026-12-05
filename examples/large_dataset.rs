//! Generate a large contacts CSV — enough rows to exercise an import pipeline at scale.
//!
//! Run: `cargo run --example large_dataset -- out.csv 120000`
//!
//! The data is deliberately mixed: most rows are unique (created), ~5% repeat an
//! earlier email (match-or-create → updated), and ~2% have a malformed email
//! (rejected) — so an import report shows created / updated / failed at scale.

use std::fs::File;
use std::io::{BufWriter, Write};

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "large-contacts.csv".to_string());
    let rows: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(120_000);

    let firsts = [
        "Ada",
        "Grace",
        "Alan",
        "Katherine",
        "Linus",
        "Margaret",
        "Dennis",
        "Barbara",
        "Edsger",
        "Radia",
        "Ken",
        "Joan",
        "Tim",
        "Hedy",
        "Guido",
        "Shafi",
        "Bjarne",
        "Karen",
        "Vint",
        "Anita",
    ];
    let lasts = [
        "Lovelace",
        "Hopper",
        "Turing",
        "Johnson",
        "Torvalds",
        "Hamilton",
        "Ritchie",
        "Liskov",
        "Dijkstra",
        "Perlman",
        "Thompson",
        "Clarke",
        "Berners Lee",
        "Lamarr",
        "van Rossum",
        "Goldwasser",
        "Stroustrup",
        "Sparck Jones",
        "Cerf",
        "Borg",
    ];

    let companies = [
        "Globex",
        "Initech",
        "Umbrella",
        "Hooli",
        "Stark Industries",
        "Wayne Enterprises",
        "Acme",
        "Cyberdyne",
        "Soylent",
        "Wonka",
    ];

    let file = File::create(&path).unwrap();
    let mut w = BufWriter::new(file);
    writeln!(w, "Full Name,Email,Company").unwrap();

    for i in 0..rows {
        let name = format!(
            "{} {}",
            firsts[i % firsts.len()],
            lasts[(i / firsts.len()) % lasts.len()]
        );
        let email = if i >= 20 && i % 20 == 0 {
            // Repeat the immediately-preceding (always-created) row's email → the
            // match-or-create resolver matches it and UPDATES instead of duplicating.
            format!("user{}@example.com", i - 1)
        } else if i % 50 == 0 {
            // Malformed (no `@`) → rejected.
            format!("user{i}-at-example.com")
        } else {
            format!("user{i}@example.com")
        };
        let company = companies[(i / 7) % companies.len()];
        writeln!(w, "{name},{email},{company}").unwrap();
    }

    w.flush().unwrap();
    println!("wrote {rows} rows to {path}");
}
