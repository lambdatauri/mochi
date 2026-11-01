//! `mochi-core::animals` against the Python reference in
//! `scripts/build_animal_pack.py` (ADR 0029).
//!
//! The fixture is cut from the real species table: the rows nearest to four
//! public sample crops, with each crop's BioCLIP 2 embedding and the tags the
//! reference gives it over those rows. Regenerate it with
//! `build_animal_pack.py --fixture mochi-core/tests/fixtures/animals`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use mochi_core::animals::{SpeciesTable, animal_tags, broad_names};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    embedding: Vec<f32>,
    top: usize,
    top_probability: f32,
    tags: Vec<String>,
}

fn load(dir: &Path) -> SpeciesTable {
    let names = std::fs::read_to_string(dir.join("species-v1.json")).unwrap();
    let vectors = std::fs::read(dir.join("species-v1.f16")).unwrap();
    SpeciesTable::parse(&names, &vectors).unwrap()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/animals")
}

fn cases() -> Vec<Case> {
    serde_json::from_str(&std::fs::read_to_string(fixtures().join("cases.json")).unwrap()).unwrap()
}

#[test]
fn tags_match_the_python_reference() {
    let table = load(&fixtures());
    for (n, case) in cases().iter().enumerate() {
        let probabilities = table.probabilities(&case.embedding).unwrap();
        let top = probabilities.iter().enumerate().fold(0, |best, (i, p)| {
            if *p > probabilities[best] { i } else { best }
        });
        assert_eq!(top, case.top, "case {n}: top row");
        assert!(
            (probabilities[top] - case.top_probability).abs() < 1e-3,
            "case {n}: {} against {}",
            probabilities[top],
            case.top_probability
        );
        assert_eq!(
            animal_tags(&table, broad_names(), &probabilities),
            case.tags,
            "case {n}"
        );
    }
}

/// The built table, by path: `MOCHI_ANIMAL_PACK=/dir cargo test -p mochi-core
/// --release --test animals -- --ignored --nocapture`.
#[test]
#[ignore = "needs the built animal pack; set MOCHI_ANIMAL_PACK"]
fn the_built_table_names_the_sample_cat() {
    let dir = PathBuf::from(std::env::var_os("MOCHI_ANIMAL_PACK").expect("set MOCHI_ANIMAL_PACK"));
    let started = Instant::now();
    let table = load(&dir);
    eprintln!(
        "{} species parsed in {:.2} s",
        table.len(),
        started.elapsed().as_secs_f64()
    );
    let cat = &cases()[0];
    let started = Instant::now();
    let probabilities = table.probabilities(&cat.embedding).unwrap();
    let tags = animal_tags(&table, broad_names(), &probabilities);
    eprintln!(
        "scored in {:.1} ms: {tags:?}",
        started.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(tags, ["cat", "carnivore", "mammal"]);
}
