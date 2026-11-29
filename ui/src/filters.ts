import type { LibraryFacetsDto } from "./bindings/LibraryFacetsDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";
import type { MediaKindDto } from "./bindings/MediaKindDto";
import { activeLanguage, defineMessages } from "./i18n";

const messages = defineMessages({
  en: {
    orphans: "Including orphaned files",
    search: (query: string) => `Search: ${query}`,
    group: (name: string) => `Group: ${name}`,
  },
  es: {
    orphans: "Incluye archivos huérfanos",
    search: (query: string) => `Búsqueda: ${query}`,
    group: (name: string) => `Grupo: ${name}`,
  },
});

export type FilterField = Exclude<keyof LibraryFilterDto, "kind" | "query" | "groupId" | "includeOrphaned">;
/** No filter within a library section; `null` spans every section (ADR 0034). */
export const emptyFilter = (kind: MediaKindDto | null = "raw"): LibraryFilterDto => ({
  kind, includeOrphaned: false, query: null, years: [], months: [], cameraModels: [], lenses: [], iso: [],
  apertures: [], focalLengths: [], keywordIds: [], categories: [], groupId: null,
});
export const filterFields: FilterField[] = ["years", "months", "cameraModels", "lenses", "iso",
  "apertures", "focalLengths", "keywordIds", "categories"];

export function toggleFilterValue(filter: LibraryFilterDto, field: FilterField,
  value: string | number): LibraryFilterDto {
  const values = filter[field] as (string | number)[];
  return { ...filter, [field]: values.includes(value) ? values.filter((item) => item !== value)
    : [...values, value] };
}

export const isFilterEmpty = (filter: LibraryFilterDto): boolean =>
  !filter.query && !filter.groupId && !filter.includeOrphaned && filterFields.every((field) => filter[field].length === 0);

export type FilterChip = {
  key: string; label: string; field: FilterField | "query" | "groupId" | "includeOrphaned"; value: string | number;
};

export function filterChips(filter: LibraryFilterDto, facets: LibraryFacetsDto | null,
  groupName?: string): FilterChip[] {
  const t = messages[activeLanguage()];
  const chips: FilterChip[] = [];
  if (filter.query) chips.push({ key: "query", label: t.search(filter.query), field: "query", value: filter.query });
  if (filter.includeOrphaned) chips.push({ key: "includeOrphaned", label: t.orphans,
    field: "includeOrphaned", value: "true" });
  if (filter.groupId) chips.push({ key: "groupId", label: t.group(groupName ?? filter.groupId), field: "groupId", value: filter.groupId });
  const facetKeys: Record<FilterField, Exclude<keyof LibraryFacetsDto, "stale">> = {
    years: "years", months: "months", cameraModels: "cameraModels", lenses: "lenses",
    iso: "iso", apertures: "apertures", focalLengths: "focalLengths",
    keywordIds: "tags", categories: "categories",
  };
  for (const field of filterFields) {
    for (const value of filter[field]) {
      const label = facets?.[facetKeys[field]].find((item) => item.id === String(value))?.label ?? String(value);
      chips.push({ key: `${field}:${value}`, label, field, value });
    }
  }
  return chips;
}
