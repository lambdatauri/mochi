import { emptyFilter, filterChips, isFilterEmpty, toggleFilterValue } from "./filters";
import { applyLanguage } from "./i18n";

it("starts empty and toggles one value without changing other facets", () => {
  const empty = emptyFilter();
  expect(isFilterEmpty(empty)).toBe(true);
  expect(empty.kind).toBe("raw");
  // The section is not a filter the user can clear.
  expect(isFilterEmpty(emptyFilter("processed"))).toBe(true);
  expect(emptyFilter(null).kind).toBeNull();
  const years = toggleFilterValue(empty, "years", 2026);
  const camera = toggleFilterValue(years, "cameraModels", "EOS 5D");
  expect(camera.years).toEqual([2026]);
  expect(camera.cameraModels).toEqual(["EOS 5D"]);
  expect(empty.years).toEqual([]);
  expect(toggleFilterValue(camera, "years", 2026).years).toEqual([]);
  expect(isFilterEmpty(camera)).toBe(false);
});

it("uses facet labels for chips and falls back to ids for absent values", () => {
  const filter = { ...emptyFilter(), keywordIds: ["tag-1", "tag-2"], groupId: "group-1", query: "oak" };
  const chips = filterChips(filter, {
    years: [], months: [], cameraModels: [], lenses: [], iso: [], apertures: [],
    focalLengths: [], tags: [{ id: "tag-1", label: "forest", count: 0 }], categories: [], stale: false,
  }, "Favorites");
  expect(chips.map((chip) => chip.label)).toEqual(["Search: oak", "Group: Favorites", "forest", "tag-2"]);
});

it("labels search and group chips in Spanish", () => {
  applyLanguage("es");
  const filter = { ...emptyFilter(), groupId: "group-1", query: "oak" };
  expect(filterChips(filter, null, "Favorites").map((chip) => chip.label))
    .toEqual(["Búsqueda: oak", "Grupo: Favorites"]);
});
