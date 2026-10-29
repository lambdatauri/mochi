use std::collections::HashSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetValue {
    pub id: String,
    pub label: String,
    pub count: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LibraryFacets {
    pub years: Vec<FacetValue>,
    pub months: Vec<FacetValue>,
    pub camera_models: Vec<FacetValue>,
    pub lenses: Vec<FacetValue>,
    pub iso: Vec<FacetValue>,
    pub apertures: Vec<FacetValue>,
    pub focal_lengths: Vec<FacetValue>,
    pub tags: Vec<FacetValue>,
    pub categories: Vec<FacetValue>,
}

pub(crate) fn selected(values: &mut Vec<FacetValue>, ids: impl IntoIterator<Item = String>) {
    let existing: HashSet<String> = values.iter().map(|v| v.id.clone()).collect();
    for id in ids {
        if !existing.contains(&id) && !values.iter().any(|v| v.id == id) {
            values.push(FacetValue {
                label: id.clone(),
                id,
                count: 0,
            });
        }
    }
}

#[cfg(test)]
pub(crate) fn library_facets(
    connection: &rusqlite::Connection,
    filter: &crate::LibraryFilter,
) -> Result<LibraryFacets, crate::DbError> {
    let snapshot = crate::FacetSnapshot::build(connection, 0)?;
    let resolved = snapshot.resolve(connection, filter)?;
    Ok(snapshot.count(filter, &resolved))
}
