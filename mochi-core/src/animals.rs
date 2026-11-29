//! The animal pack's naming rule (implementation plan §6.7, ADR 0029):
//! which tags one animal crop earns from its BioCLIP 2 embedding. The species
//! table (`species-v1.json` and `species-v1.f16`) is built by
//! `scripts/build_animal_pack.py`, which also holds the Python reference this
//! module is tested against. The species curation
//! (`species-curation-v1.json`, from `scripts/build_species_curation.py`)
//! removes, merges, and renames rows when the table loads.

use std::collections::HashMap;
use std::sync::OnceLock;

use half::{f16, slice::HalfFloatSliceExt};
use serde::Deserialize;

/// The species table format and content this build reads.
pub const SPECIES_TABLE_VERSION: u32 = 1;
/// The species curation format and content this build applies.
pub const SPECIES_CURATION_VERSION: u32 = 1;
/// Minimum probability for naming the species itself.
pub const SPECIES_MIN: f32 = 0.5;
/// Minimum summed probability for adding a broader group's name.
pub const BROAD_MIN: f32 = 0.5;

#[derive(Debug, thiserror::Error)]
pub enum SpeciesTableError {
    #[error("malformed names JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported species table version: {0}")]
    Version(u32),
    #[error("species count does not match taxa length")]
    Count,
    #[error("taxon {row} has {length} strings, expected eight")]
    EntryLength { row: usize, length: usize },
    #[error("taxon {0} has an empty genus or epithet")]
    EmptyName(usize),
    #[error("vector byte length does not match count and dimensions")]
    VectorLength,
    #[error("dimensions must be positive")]
    Dimensions,
    #[error("logit scale or vector contains a non-finite value")]
    NonFinite,
    #[error("unsupported species curation version: {0}")]
    CurationVersion(u32),
    #[error("curation merges {0} into a species of another genus")]
    CrossGenusMerge(String),
}

/// Rows removed, merged, and renamed when a table loads (ADR 0029).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesCuration {
    version: u32,
    /// Binomials removed before the softmax.
    exclude: Vec<String>,
    /// Binomial whose probability is added to another of the same genus.
    merge: HashMap<String, String>,
    /// Binomial to replacement common name.
    names: HashMap<String, String>,
}

impl SpeciesCuration {
    pub fn parse(json: &str) -> Result<Self, SpeciesTableError> {
        let curation: Self = serde_json::from_str(json)?;
        if curation.version != SPECIES_CURATION_VERSION {
            return Err(SpeciesTableError::CurationVersion(curation.version));
        }
        for (alias, target) in &curation.merge {
            if alias.split(' ').next() != target.split(' ').next() || alias == target {
                return Err(SpeciesTableError::CrossGenusMerge(alias.clone()));
            }
        }
        Ok(curation)
    }
}

/// The built-in curation for the published table, parsed once.
#[must_use]
pub fn species_curation() -> &'static SpeciesCuration {
    static CURATION: OnceLock<SpeciesCuration> = OnceLock::new();
    CURATION.get_or_init(|| {
        SpeciesCuration::parse(include_str!("animals/species-curation-v1.json"))
            .expect("built-in species curation must be valid")
    })
}

/// A species' ranks, from kingdom to epithet, and its common name.
#[derive(Debug)]
pub struct Taxon {
    pub ranks: [String; 7],
    pub common_name: Option<String>,
}

impl Taxon {
    /// The genus and species epithet, such as "Branta canadensis".
    #[must_use]
    pub fn binomial(&self) -> String {
        format!("{} {}", self.ranks[5], self.ranks[6])
    }

    /// The common name when present, otherwise the binomial.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.common_name.clone().unwrap_or_else(|| self.binomial())
    }
}

#[derive(Deserialize)]
struct Names {
    version: u32,
    dims: usize,
    count: usize,
    logit_scale: f32,
    taxa: Vec<Vec<String>>,
}

/// Species text vectors and the lineages used for broader tags.
#[derive(Debug)]
pub struct SpeciesTable {
    dims: usize,
    logit_scale: f32,
    taxa: Vec<Taxon>,
    vectors: Vec<f16>,
    // Each row has group IDs for phylum through genus.
    groups: Vec<[usize; 5]>,
    // Rows whose probability is reported under another row.
    merged_into: Vec<Option<usize>>,
}

fn lineage_groups(taxa: &[Taxon]) -> Vec<[usize; 5]> {
    let mut groups = vec![[0; 5]; taxa.len()];
    for rank in 1..=5 {
        let mut ids = HashMap::new();
        for (row, taxon) in taxa.iter().enumerate() {
            let next = ids.len();
            groups[row][rank - 1] = *ids.entry(&taxon.ranks[..=rank]).or_insert(next);
        }
    }
    groups
}

impl SpeciesTable {
    pub fn parse(names_json: &str, vectors: &[u8]) -> Result<Self, SpeciesTableError> {
        let names: Names = serde_json::from_str(names_json)?;
        if names.version != SPECIES_TABLE_VERSION {
            return Err(SpeciesTableError::Version(names.version));
        }
        if names.dims == 0 {
            return Err(SpeciesTableError::Dimensions);
        }
        if names.count != names.taxa.len() {
            return Err(SpeciesTableError::Count);
        }
        if !names.logit_scale.is_finite() {
            return Err(SpeciesTableError::NonFinite);
        }
        let byte_length = names
            .count
            .checked_mul(names.dims)
            .and_then(|n| n.checked_mul(2));
        if byte_length != Some(vectors.len()) {
            return Err(SpeciesTableError::VectorLength);
        }
        let mut taxa = Vec::with_capacity(names.count);
        for (row, mut entry) in names.taxa.into_iter().enumerate() {
            if entry.len() != 8 {
                return Err(SpeciesTableError::EntryLength {
                    row,
                    length: entry.len(),
                });
            }
            let common_name = entry.pop().filter(|name| !name.is_empty());
            let ranks: [String; 7] = entry.try_into().expect("seven ranks remain");
            if ranks[5].is_empty() || ranks[6].is_empty() {
                return Err(SpeciesTableError::EmptyName(row));
            }
            taxa.push(Taxon { ranks, common_name });
        }
        let vectors: Vec<f16> = vectors
            .chunks_exact(2)
            .map(|bytes| f16::from_le_bytes([bytes[0], bytes[1]]))
            .collect();
        if vectors.iter().any(|value| !value.is_finite()) {
            return Err(SpeciesTableError::NonFinite);
        }
        Ok(Self {
            dims: names.dims,
            logit_scale: names.logit_scale,
            groups: lineage_groups(&taxa),
            merged_into: vec![None; taxa.len()],
            taxa,
            vectors,
        })
    }

    /// Apply a curation: drop excluded rows, rename, and report merged rows'
    /// probability under their target. Names absent from this table are
    /// ignored, as are merges whose target was excluded.
    #[must_use]
    pub fn curated(self, curation: &SpeciesCuration) -> Self {
        let excluded: std::collections::HashSet<&str> =
            curation.exclude.iter().map(String::as_str).collect();
        let mut taxa = Vec::with_capacity(self.taxa.len());
        let mut vectors = Vec::with_capacity(self.vectors.len());
        for (taxon, row) in self
            .taxa
            .into_iter()
            .zip(self.vectors.chunks_exact(self.dims))
        {
            let binomial = taxon.binomial();
            if excluded.contains(binomial.as_str()) {
                continue;
            }
            let common_name = curation.names.get(&binomial).cloned().or(taxon.common_name);
            taxa.push(Taxon {
                ranks: taxon.ranks,
                common_name,
            });
            vectors.extend_from_slice(row);
        }
        let rows: HashMap<String, usize> = taxa
            .iter()
            .enumerate()
            .map(|(row, taxon)| (taxon.binomial(), row))
            .collect();
        let mut merged_into = vec![None; taxa.len()];
        for (alias, target) in &curation.merge {
            if let (Some(&alias), Some(&target)) = (rows.get(alias), rows.get(target)) {
                merged_into[alias] = Some(target);
            }
        }
        Self {
            dims: self.dims,
            logit_scale: self.logit_scale,
            groups: lineage_groups(&taxa),
            merged_into,
            taxa,
            vectors,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.taxa.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.taxa.is_empty()
    }

    #[must_use]
    pub fn dims(&self) -> usize {
        self.dims
    }

    /// The taxon at a row. Panics if the row is out of bounds.
    #[must_use]
    pub fn taxon(&self, i: usize) -> &Taxon {
        &self.taxa[i]
    }

    /// Stable softmax over every species. Invalid dimensions or non-finite
    /// embeddings or logits return none. An empty table returns an empty vector.
    #[must_use]
    pub fn probabilities(&self, embedding: &[f32]) -> Option<Vec<f32>> {
        if embedding.len() != self.dims || embedding.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let chunk_len = self.dims.checked_mul(self.len().min(256))?;
        if self.is_empty() {
            return Some(Vec::new());
        }
        let mut buffer = vec![0.0; chunk_len];
        let mut logits = Vec::with_capacity(self.len());
        for chunk in self.vectors.chunks(chunk_len) {
            let converted = &mut buffer[..chunk.len()];
            chunk.convert_to_f32_slice(converted);
            for row in converted.chunks_exact(self.dims) {
                let dot: f32 = row.iter().zip(embedding).map(|(a, b)| a * b).sum();
                let logit = self.logit_scale * dot;
                if !logit.is_finite() {
                    return None;
                }
                logits.push(logit);
            }
        }
        let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for logit in &mut logits {
            *logit = (*logit - max).exp();
        }
        let sum: f32 = logits.iter().sum();
        for logit in &mut logits {
            *logit /= sum;
        }
        for (row, target) in self.merged_into.iter().enumerate() {
            if let Some(target) = *target {
                logits[target] += logits[row];
                logits[row] = 0.0;
            }
        }
        Some(logits)
    }
}

/// Plain English names for scientific taxa.
#[derive(Debug)]
pub struct BroadNames(HashMap<String, String>);

impl BroadNames {
    pub fn parse(json: &str) -> Result<Self, SpeciesTableError> {
        Ok(Self(serde_json::from_str(json)?))
    }

    #[must_use]
    pub fn get(&self, taxon: &str) -> Option<&str> {
        self.0.get(taxon).map(String::as_str)
    }
}

/// The curated broad names, parsed once.
#[must_use]
pub fn broad_names() -> &'static BroadNames {
    static NAMES: OnceLock<BroadNames> = OnceLock::new();
    NAMES.get_or_init(|| {
        BroadNames::parse(include_str!("animals/broad-names-v1.json"))
            .expect("built-in broad names must be valid")
    })
}

/// Tags for one crop, most specific first, without duplicates.
#[must_use]
pub fn animal_tags(table: &SpeciesTable, broad: &BroadNames, probabilities: &[f32]) -> Vec<String> {
    if probabilities.is_empty()
        || probabilities.len() != table.len()
        || probabilities.iter().any(|p| !p.is_finite() || *p < 0.0)
    {
        return Vec::new();
    }
    let mut top = 0;
    for i in 1..probabilities.len() {
        if probabilities[i] > probabilities[top] {
            top = i;
        }
    }
    let mut tags = Vec::new();
    if probabilities[top] >= SPECIES_MIN {
        tags.push(table.taxon(top).display_name().to_lowercase());
    }
    let mut sums = [0.0; 5];
    for (groups, probability) in table.groups.iter().zip(probabilities) {
        for rank in 0..5 {
            if groups[rank] == table.groups[top][rank] {
                sums[rank] += probability;
            }
        }
    }
    for rank in (1..=5).rev() {
        let name = &table.taxon(top).ranks[rank];
        if !name.is_empty()
            && sums[rank - 1] >= BROAD_MIN
            && let Some(tag) = broad.get(name)
        {
            let tag = tag.to_lowercase();
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn names() -> Value {
        json!({"version": 1, "dims": 4, "count": 4, "logit_scale": 10.0,
        "taxa": [
            ["Animalia", "Chordata", "Aves", "Anseriformes", "Anatidae", "Branta", "canadensis", "Canada Goose"],
            ["Animalia", "Chordata", "Aves", "Anseriformes", "Anatidae", "Anas", "platyrhynchos", ""],
            ["Animalia", "Chordata", "Aves", "OtherOrder", "Anatidae", "Other", "species", "Other Bird"],
            ["Animalia", "Chordata", "Mammalia", "Artiodactyla", "Cervidae", "Cervus", "elaphus", "Red Deer"]
        ]})
    }

    fn vectors() -> Vec<u8> {
        (0..4)
            .flat_map(|row| {
                (0..4).flat_map(move |column| {
                    f16::from_f32(if row == column { 1.0 } else { 0.0 }).to_le_bytes()
                })
            })
            .collect()
    }

    fn table() -> SpeciesTable {
        SpeciesTable::parse(&names().to_string(), &vectors()).unwrap()
    }

    fn broad() -> BroadNames {
        BroadNames::parse(
            r#"{"Anatidae":"Duck","Aves":"Bird","Cervidae":"Deer","Mammalia":"Mammal"}"#,
        )
        .unwrap()
    }

    #[test]
    fn parses_names_and_dimensions() {
        let table = table();
        assert_eq!(table.len(), 4);
        assert!(!table.is_empty());
        assert_eq!(table.dims(), 4);
        assert_eq!(table.taxon(0).binomial(), "Branta canadensis");
        assert_eq!(table.taxon(0).display_name(), "Canada Goose");
        assert_eq!(table.taxon(1).common_name, None);
        assert_eq!(broad().get("unknown"), None);
    }

    #[test]
    fn rejects_invalid_tables() {
        assert!(matches!(
            SpeciesTable::parse("{", &[]),
            Err(SpeciesTableError::Json(_))
        ));
        for (field, value) in [
            ("version", json!(2)),
            ("count", json!(5)),
            ("dims", json!(0)),
        ] {
            let mut names = names();
            names[field] = value;
            let error = SpeciesTable::parse(&names.to_string(), &vectors()).unwrap_err();
            assert!(match field {
                "version" => matches!(error, SpeciesTableError::Version(2)),
                "count" => matches!(error, SpeciesTableError::Count),
                _ => matches!(error, SpeciesTableError::Dimensions),
            });
        }
        for bytes in [&vectors()[..31], &vectors()[..30]] {
            assert!(matches!(
                SpeciesTable::parse(&names().to_string(), bytes),
                Err(SpeciesTableError::VectorLength)
            ));
        }
        let mut short = names();
        short["taxa"][0].as_array_mut().unwrap().pop();
        assert!(matches!(
            SpeciesTable::parse(&short.to_string(), &vectors()),
            Err(SpeciesTableError::EntryLength { row: 0, length: 7 })
        ));
        for rank in [5, 6] {
            let mut empty = names();
            empty["taxa"][0][rank] = json!("");
            assert!(matches!(
                SpeciesTable::parse(&empty.to_string(), &vectors()),
                Err(SpeciesTableError::EmptyName(0))
            ));
        }
        for bad in [f16::NAN, f16::INFINITY, f16::NEG_INFINITY] {
            let mut bytes = vectors();
            bytes[..2].copy_from_slice(&bad.to_le_bytes());
            assert!(matches!(
                SpeciesTable::parse(&names().to_string(), &bytes),
                Err(SpeciesTableError::NonFinite)
            ));
        }
        let huge_scale = names().to_string().replace("10.0", "1e39");
        assert!(SpeciesTable::parse(&huge_scale, &vectors()).is_err());
        assert!(BroadNames::parse(r#"{"Aves":1}"#).is_err());
    }

    #[test]
    fn probabilities_are_stable_and_choose_the_matching_row() {
        let mut names = names();
        names["logit_scale"] = json!(1000.0);
        let table = SpeciesTable::parse(&names.to_string(), &vectors()).unwrap();
        let probabilities = table.probabilities(&[0.0, 1.0, 0.0, 0.0]).unwrap();
        assert!((probabilities.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!(probabilities[1] > 0.99);
        assert_eq!(table.probabilities(&[1.0; 3]), None);
        assert_eq!(table.probabilities(&[f32::NAN; 4]), None);
        assert_eq!(table.probabilities(&[f32::MAX; 4]), None);
    }

    #[test]
    fn conversion_handles_multiple_chunks_and_a_partial_chunk() {
        let mut names = names();
        let taxa = names["taxa"][0].clone();
        names["taxa"] = json!(vec![taxa; 513]);
        names["count"] = json!(513);
        let bytes: Vec<u8> = (0..513).flat_map(|_| vectors()[..8].to_vec()).collect();
        let table = SpeciesTable::parse(&names.to_string(), &bytes).unwrap();
        let probabilities = table.probabilities(&[1.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(probabilities.len(), 513);
        assert!(
            probabilities
                .iter()
                .all(|p| (*p - 1.0 / 513.0).abs() < 1e-6)
        );
    }

    #[test]
    fn names_species_by_common_name_or_binomial() {
        assert_eq!(
            animal_tags(&table(), &broad(), &[0.9, 0.05, 0.04, 0.01]),
            ["canada goose", "duck", "bird"]
        );
        assert_eq!(
            animal_tags(&table(), &broad(), &[0.05, 0.9, 0.04, 0.01]),
            ["anas platyrhynchos", "duck", "bird"]
        );
        assert_eq!(
            animal_tags(&table(), &broad(), &[0.5, 0.5, 0.0, 0.0])[0],
            "canada goose"
        );
    }

    #[test]
    fn uncertain_species_earn_only_broad_names() {
        assert_eq!(
            animal_tags(&table(), &broad(), &[0.3, 0.3, 0.2, 0.2]),
            ["duck", "bird"]
        );
        let mut names = names();
        names["taxa"][0] = json!([
            "Animalia",
            "Chordata",
            "Mammalia",
            "Artiodactyla",
            "Cervidae",
            "Dama",
            "dama",
            "Fallow Deer"
        ]);
        names["taxa"][1] = json!([
            "Animalia",
            "Chordata",
            "Mammalia",
            "Artiodactyla",
            "Cervidae",
            "Alces",
            "alces",
            "Moose"
        ]);
        let table = SpeciesTable::parse(&names.to_string(), &vectors()).unwrap();
        assert_eq!(
            animal_tags(&table, &broad(), &[0.3, 0.25, 0.2, 0.25]),
            ["deer", "mammal"]
        );
    }

    #[test]
    fn groups_compare_the_whole_lineage() {
        assert_eq!(
            animal_tags(&table(), &broad(), &[0.3, 0.1, 0.3, 0.3]),
            ["bird"]
        );
        for rank in 0..4 {
            let mut names = names();
            names["taxa"][1][rank] = json!("");
            let table = SpeciesTable::parse(&names.to_string(), &vectors()).unwrap();
            assert!(
                !animal_tags(&table, &broad(), &[0.4, 0.3, 0.1, 0.2]).contains(&"duck".to_owned())
            );
        }
    }

    #[test]
    fn tags_follow_rank_order_and_remove_duplicates() {
        let broad = BroadNames::parse(r#"{"Branta":"CANADA GOOSE","Anatidae":"Duck","Anseriformes":"DUCK","Aves":"Bird","Chordata":"Vertebrate"}"#).unwrap();
        assert_eq!(
            animal_tags(&table(), &broad, &[0.9, 0.05, 0.04, 0.01]),
            ["canada goose", "duck", "bird", "vertebrate"]
        );
    }

    #[test]
    fn invalid_probabilities_earn_no_tags() {
        for probabilities in [
            &[][..],
            &[1.0],
            &[f32::NAN; 4],
            &[f32::INFINITY; 4],
            &[-1.0; 4],
        ] {
            assert!(animal_tags(&table(), &broad(), probabilities).is_empty());
        }
        let mut names = names();
        names["count"] = json!(0);
        names["taxa"] = json!([]);
        let table = SpeciesTable::parse(&names.to_string(), &[]).unwrap();
        assert!(table.is_empty());
        assert_eq!(table.probabilities(&[0.0; 4]), Some(vec![]));
        assert!(animal_tags(&table, &broad(), &[]).is_empty());
    }

    fn curation(json: Value) -> SpeciesCuration {
        SpeciesCuration::parse(&json.to_string()).unwrap()
    }

    #[test]
    fn curation_excludes_renames_and_merges_rows() {
        let table = table().curated(&curation(json!({"version": 1,
            "exclude": ["Other species", "Not inthetable"],
            "merge": {"Anas platyrhynchos": "Anas missing", "Branta other": "Branta canadensis"},
            "names": {"Anas platyrhynchos": "mallard", "Cervus elaphus": "red deer"}})));
        assert_eq!(table.len(), 3);
        assert_eq!(table.taxon(1).display_name(), "mallard");
        assert_eq!(table.taxon(2).display_name(), "red deer");
        // Rows after the excluded one keep their own vectors.
        let probabilities = table.probabilities(&[0.0, 0.0, 0.0, 1.0]).unwrap();
        assert_eq!(probabilities.len(), 3);
        assert!(probabilities[2] > 0.99);
        assert_eq!(animal_tags(&table, &broad(), &probabilities)[0], "red deer");
    }

    #[test]
    fn merged_rows_report_their_probability_under_the_target() {
        let table = table().curated(&curation(json!({"version": 1, "exclude": [],
            "merge": {"Anas platyrhynchos": "Anas other"}, "names": {}})));
        assert!(table.merged_into.iter().all(Option::is_none));
        let names = json!({"version": 1, "dims": 2, "count": 2, "logit_scale": 1.0, "taxa": [
            ["Animalia", "Chordata", "Mammalia", "Artiodactyla", "Bovidae", "Bos", "javanicus", "Banteng"],
            ["Animalia", "Chordata", "Mammalia", "Artiodactyla", "Bovidae", "Bos", "taurus", "Cattle"]]});
        let vectors: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0]
            .iter()
            .flat_map(|v| f16::from_f32(*v).to_le_bytes())
            .collect();
        let table = SpeciesTable::parse(&names.to_string(), &vectors)
            .unwrap()
            .curated(&curation(json!({"version": 1, "exclude": [],
                "merge": {"Bos javanicus": "Bos taurus"}, "names": {"Bos taurus": "cattle"}})));
        let probabilities = table.probabilities(&[1.0, 0.0]).unwrap();
        assert_eq!(probabilities[0], 0.0);
        assert!((probabilities[1] - 1.0).abs() < 1e-6);
        assert_eq!(
            animal_tags(&table, &BroadNames::parse("{}").unwrap(), &probabilities),
            ["cattle"]
        );
    }

    #[test]
    fn curations_must_match_the_version_and_stay_within_a_genus() {
        let parse = |json: Value| SpeciesCuration::parse(&json.to_string());
        assert!(matches!(
            parse(json!({"version": 2, "exclude": [], "merge": {}, "names": {}})),
            Err(SpeciesTableError::CurationVersion(2))
        ));
        assert!(matches!(
            parse(
                json!({"version": 1, "exclude": [], "merge": {"Bos taurus": "Ovis aries"}, "names": {}})
            ),
            Err(SpeciesTableError::CrossGenusMerge(_))
        ));
        assert!(
            parse(json!({"version": 1, "exclude": [], "merge": {}, "names": {}, "extra": 1}))
                .is_err()
        );
    }

    #[test]
    fn the_built_in_curation_is_valid_and_lowercase() {
        let curation = species_curation();
        assert!(curation.exclude.len() > 1000);
        assert_eq!(
            curation.merge.get("Ovis gmelini").map(String::as_str),
            Some("Ovis aries")
        );
        assert!(
            curation
                .names
                .values()
                .all(|name| *name == name.to_lowercase())
        );
        assert!(std::ptr::eq(curation, species_curation()));
    }

    #[test]
    fn curated_names_are_lowercase() {
        let names = broad_names();
        assert!(!names.0.is_empty());
        assert_eq!(names.get("Aves"), Some("bird"));
        assert!(names.0.values().all(|name| *name == name.to_lowercase()));
        assert!(std::ptr::eq(names, broad_names()));
    }
}
