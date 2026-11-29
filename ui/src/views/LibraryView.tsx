import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { api, errorMessage, onFacetsReady } from "../api";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { FacetValueDto } from "../bindings/FacetValueDto";
import type { GroupSummaryDto } from "../bindings/GroupSummaryDto";
import type { LibraryFacetsDto } from "../bindings/LibraryFacetsDto";
import type { LibraryFilterDto } from "../bindings/LibraryFilterDto";
import { AssetGrid, type SelectModifiers } from "../components/AssetGrid";
import { Dialog } from "../components/Dialog";
import { ResizeHandle } from "../components/ResizeHandle";
import { TagInput } from "../components/TagInput";
import { useToast } from "../components/Toast";
import { assetMenuItems, useAnalyze } from "../useAnalyze";
import { useOpenInEditor } from "../useOpenInEditor";
import { emptyFilter, filterChips, isFilterEmpty, toggleFilterValue, type FilterField } from "../filters";
import { formatCount, plural } from "../format";
import { FILTER_PANE, TILE_SIZE, usePaneWidth } from "../layout";
import { useLibrary } from "../useLibrary";
import { usePersistentNumber } from "../usePersistentState";
import { applyClick, emptySelection, type SelectionState } from "../selection";
import { AssetPanel } from "./AssetPanel";
import { defineMessages, LOCALES, useLanguage, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    filters: "Filters",
    loadingFilters: "Loading filters…",
    date: "Date",
    months: "Months",
    camera: "Camera",
    models: "Models",
    lenses: "Lenses",
    exposure: "Exposure",
    aperture: "Aperture",
    focalLength: "Focal length",
    tags: "Tags",
    filterTags: "Filter tags",
    findTags: "Find tags",
    showLess: "Show less",
    showMore: "Show more",
    categories: "Categories",
    invalidName: "Name must be 1–120 characters.",
    groupCreated: "Group created",
    openGroup: "Open group",
    addedToGroup: "Added to group",
    resizeFilters: "Resize filters",
    processed: "Processed",
    library: "Library",
    search: "Search library",
    searchPlaceholder: "Search descriptions, tags, categories, names, folders",
    orphansHelp: "Orphaned files are indexed images whose original folder is no longer available.",
    showOrphans: "Show orphaned files",
    thumbnailSize: "Thumbnail size",
    selectLoaded: "Select all loaded",
    activeFilters: "Active filters",
    clearAll: "Clear all",
    analyzeMatching: "Analyze matching images",
    selectionActions: "Selection actions",
    createGroup: "Create group",
    addToGroup: "Add to group",
    analyze: "Analyze",
    clear: "Clear",
    manageFolders: "Manage folders",
    loading: "Loading…",
    loadFailed: "Images could not be loaded.",
    noMatches: "No images match your filters.",
    noProcessed: "No processed images yet",
    processedHelp: "TIFF files (.tif, .tiff) in your folders appear here, newest capture first.",
    emptyLibrary: "Your library is empty",
    emptyHelp: "Add a photo folder and Mochi will index its images here.",
    addFolder: "Add folder",
    name: "Name",
    groupName: "Group name",
    manualTags: "Manual tags",
    addGroupTag: "Add group tag",
    group: "Group",
    chooseGroup: "Choose group",
    noGroups: "No groups yet. Create one from this selection.",
    cancel: "Cancel",
    saving: "Saving…",
    yearToggle: (expanded: boolean, year: string) => `${expanded ? "Collapse" : "Expand"} ${year}`,
    summary: (images: number, duplicates: number | null) =>
      [plural(images, "image"), duplicates === null ? null : plural(duplicates, "duplicate"),
        "newest capture first"].filter((part) => part !== null).join(" · "),
    removeFilter: (label: string) => `Remove ${label}`,
    selected: (count: number) => `${formatCount(count)} selected`,
    offlineNotice: (count: number) =>
      `${plural(count, "folder")} ${count === 1 ? "is" : "are"} offline, so ${count === 1 ? "its" : "their"} `
      + "images show saved previews only and are not indexed until the disk is back.",
    viewOrphans: (count: number) => `View orphaned files (${formatCount(count)})`,
  },
  es: {
    filters: "Filtros",
    loadingFilters: "Cargando filtros…",
    date: "Fecha",
    months: "Meses",
    camera: "Cámara",
    models: "Modelos",
    lenses: "Lentes",
    exposure: "Exposición",
    aperture: "Apertura",
    focalLength: "Distancia focal",
    tags: "Etiquetas",
    filterTags: "Filtrar etiquetas",
    findTags: "Buscar etiquetas",
    showLess: "Mostrar menos",
    showMore: "Mostrar más",
    categories: "Categorías",
    invalidName: "El nombre debe tener entre 1 y 120 caracteres.",
    groupCreated: "Grupo creado",
    openGroup: "Abrir grupo",
    addedToGroup: "Se agregaron las imágenes al grupo",
    resizeFilters: "Cambiar tamaño de los filtros",
    processed: "Procesadas",
    library: "Biblioteca",
    search: "Buscar en la biblioteca",
    searchPlaceholder: "Busca descripciones, etiquetas, categorías, nombres y carpetas",
    orphansHelp: "Los archivos huérfanos son imágenes indexadas cuya carpeta original ya no está disponible.",
    showOrphans: "Mostrar archivos huérfanos",
    thumbnailSize: "Tamaño de las miniaturas",
    selectLoaded: "Seleccionar todas las imágenes cargadas",
    activeFilters: "Filtros activos",
    clearAll: "Limpiar todo",
    analyzeMatching: "Analizar las imágenes que coinciden",
    selectionActions: "Acciones de selección",
    createGroup: "Crear grupo",
    addToGroup: "Agregar al grupo",
    analyze: "Analizar",
    clear: "Limpiar",
    manageFolders: "Administrar carpetas",
    loading: "Cargando…",
    loadFailed: "No se pudieron cargar las imágenes.",
    noMatches: "Ninguna imagen coincide con tus filtros.",
    noProcessed: "Aún no hay imágenes procesadas",
    processedHelp:
      "Aquí aparecen los archivos TIFF (.tif, .tiff) de tus carpetas, con las capturas más recientes primero.",
    emptyLibrary: "Tu biblioteca está vacía",
    emptyHelp: "Agrega una carpeta de fotos y Mochi indexará sus imágenes aquí.",
    addFolder: "Agregar carpeta",
    name: "Nombre",
    groupName: "Nombre del grupo",
    manualTags: "Etiquetas manuales",
    addGroupTag: "Agregar etiqueta al grupo",
    group: "Grupo",
    chooseGroup: "Elegir grupo",
    noGroups: "Aún no hay grupos. Crea uno con esta selección.",
    cancel: "Cancelar",
    saving: "Guardando…",
    yearToggle: (expanded: boolean, year: string) => `${expanded ? "Contraer" : "Expandir"} ${year}`,
    summary: (images: number, duplicates: number | null) =>
      [plural(images, "imagen", "imágenes"), duplicates === null ? null : plural(duplicates, "duplicado"),
        "capturas más recientes primero"].filter((part) => part !== null).join(" · "),
    removeFilter: (label: string) => `Quitar ${label}`,
    selected: (count: number) => plural(count, "imagen seleccionada", "imágenes seleccionadas"),
    offlineNotice: (count: number) =>
      `${plural(count, "carpeta desconectada", "carpetas desconectadas")}. `
      + "Solo se muestran las vistas previas guardadas. La indexación se reanudará al conectar el disco.",
    viewOrphans: (count: number) => `Ver archivos huérfanos (${formatCount(count)})`,
  },
});

const REREAD_INTERVAL_MS = 1500;

/** "2026-03" as the month name, shown under its year. */
const monthLabel = (id: string, monthNames: Intl.DateTimeFormat) => {
  const [year, month] = id.split("-").map(Number);
  return year && month ? monthNames.format(Date.UTC(year, month - 1, 1)) : id;
};

/** Whether a facet has anything to show: a matching option or a selection. */
const offers = (values: FacetValueDto[] | undefined, selected: readonly unknown[]) =>
  selected.length > 0 || (values ?? []).some((item) => item.count > 0);

function Facet({ title, values, field, filter, onToggle, children }: {
  title: string; values: FacetValueDto[]; field: FilterField; filter: LibraryFilterDto;
  onToggle: (field: FilterField, value: string | number) => void; children?: ReactNode;
}) {
  const selected = (filter[field] as (string | number)[]).map(String);
  // Options that match nothing under the current filter are hidden unless selected.
  const shown = values.filter((item) => item.count > 0 || selected.includes(item.id));
  for (const value of selected) {
    if (!shown.some((item) => item.id === value)) shown.push({ id: value, label: value, count: 0 });
  }
  if (shown.length === 0 && !children) return null;
  return <section className="facet"><h3>{title}</h3>{children}{shown.map((item) => {
    const value = field === "years" ? Number(item.id) : item.id;
    const checked = selected.includes(item.id);
    return <label className={item.count === 0 ? "facet-value zero" : "facet-value"} key={item.id}>
      <input type="checkbox" checked={checked} onChange={() => onToggle(field, value)} />
      <span>{item.label}</span><span className="muted">{item.count}</span>
    </label>;
  })}</section>;
}

function FilterPanel({ filter, facets, error, busy, onToggle }: {
  filter: LibraryFilterDto; facets: LibraryFacetsDto | null; error: string | null;
  /** Counts for a new selection are on their way. */
  busy: boolean;
  onToggle: (field: FilterField, value: string | number) => void;
}) {
  const language = useLanguage();
  const monthNames = useMemo(() => new Intl.DateTimeFormat(LOCALES[language],
    { month: "long", timeZone: "UTC" }), [language]);
  const [expandedYears, setExpandedYears] = useState<number[]>([]);
  const t = useMessages(messages);
  const [tagSearch, setTagSearch] = useState("");
  const [showMore, setShowMore] = useState(false);
  const tags = facets?.tags.filter((tag) => tag.label.toLocaleLowerCase().includes(tagSearch.toLocaleLowerCase())) ?? [];
  const years = [...(facets?.years ?? []).filter((year) => year.count > 0 || filter.years.includes(Number(year.id))),
    ...filter.years.filter((year) => !(facets?.years ?? []).some((item) => item.id === String(year)))
      .map((year) => ({ id: String(year), label: String(year), count: 0 }))];
  return <details className={busy ? "filter-panel updating" : "filter-panel"} aria-busy={busy} open>
    <summary>{t.filters}</summary>
    {error && <p role="alert" className="notice">{error}</p>}
    {!facets && !error && <p className="muted">{t.loadingFilters}</p>}
    {years.length > 0 && <section className="facet"><h3>{t.date}</h3>{years.map((year) => {
      const number = Number(year.id);
      const checked = filter.years.includes(number);
      const expanded = expandedYears.includes(number) || filter.months.some((month) => month.startsWith(`${year.id}-`));
      return <div key={year.id}>
        <div className="facet-year"><label className={year.count === 0 ? "facet-value zero" : "facet-value"}>
          <input type="checkbox" checked={checked} onChange={() => onToggle("years", number)} />
          <span>{year.label}</span><span className="muted">{year.count}</span>
        </label><button type="button" aria-label={t.yearToggle(expanded, year.label)}
          aria-expanded={expanded} onClick={() => setExpandedYears((current) => expanded
            ? current.filter((item) => item !== number) : [...current, number])}>{expanded ? "−" : "+"}</button></div>
        {expanded && <div className="facet-months"><Facet title={t.months} values={(facets?.months ?? [])
          .filter((month) => month.id.startsWith(`${year.id}-`))
          .map((month) => ({ ...month, label: monthLabel(month.id, monthNames) }))}
          field="months" filter={filter} onToggle={onToggle} /></div>}
      </div>;
    })}</section>}
    {offers(facets?.cameraModels, filter.cameraModels) || offers(facets?.lenses, filter.lenses)
      ? <h3 className="filter-section-title">{t.camera}</h3> : null}
    <Facet title={t.models} values={facets?.cameraModels ?? []} field="cameraModels" filter={filter} onToggle={onToggle} />
    <Facet title={t.lenses} values={facets?.lenses ?? []} field="lenses" filter={filter} onToggle={onToggle} />
    {offers(facets?.iso, filter.iso) || offers(facets?.apertures, filter.apertures)
      || offers(facets?.focalLengths, filter.focalLengths)
      ? <h3 className="filter-section-title">{t.exposure}</h3> : null}
    <Facet title="ISO" values={facets?.iso ?? []} field="iso" filter={filter} onToggle={onToggle} />
    <Facet title={t.aperture} values={facets?.apertures ?? []} field="apertures" filter={filter} onToggle={onToggle} />
    <Facet title={t.focalLength} values={facets?.focalLengths ?? []} field="focalLengths" filter={filter} onToggle={onToggle} />
    {((facets?.tags.length ?? 0) > 0 || filter.keywordIds.length > 0) &&
    <Facet title={t.tags} values={showMore || tagSearch ? tags : tags.slice(0, 10)} field="keywordIds" filter={filter} onToggle={onToggle}>
      <input type="search" aria-label={t.filterTags} placeholder={t.findTags} value={tagSearch}
        onChange={(event) => setTagSearch(event.target.value)} />
      {!tagSearch && tags.length > 10 && <button type="button" onClick={() => setShowMore(!showMore)}>
        {showMore ? t.showLess : t.showMore}</button>}
    </Facet>}
    <Facet title={t.categories} values={facets?.categories ?? []} field="categories" filter={filter} onToggle={onToggle} />
  </details>;
}

export function LibraryView({
  dashboard, initialFilter, groupName, onFilterChange, onOpenGroup, onOpenActivity, onOpenFolders,
}: {
  dashboard: DashboardDto | null; initialFilter: LibraryFilterDto; groupName?: string | undefined;
  /** Reports every applied filter, including a cleared one, to the owner of the filter state. */
  onFilterChange: (filter: LibraryFilterDto) => void;
  onOpenGroup: (id: string) => void; onOpenActivity: () => void; onOpenFolders: () => void;
}) {
  const { showToast } = useToast();
  const t = useMessages(messages);
  const { analyze, pending: analyzing } = useAnalyze(onOpenActivity);
  const openIn = useOpenInEditor();
  const [filter, setFilter] = useState(initialFilter);
  const [searchText, setSearchText] = useState(initialFilter.query ?? "");
  const [facets, setFacets] = useState<LibraryFacetsDto | null>(null);
  const [facetError, setFacetError] = useState<string | null>(null);
  const facetGeneration = useRef(0);
  const lastFacetRead = useRef(0);
  const previousFacetFilter = useRef(filter);
  const [facetsPending, setFacetsPending] = useState(false);
  const [facetsReady, setFacetsReady] = useState(0);
  const previousFacetsReady = useRef(facetsReady);
  const { assets, total, hasMore, loadMore, onVisibleRange, loading, error } = useLibrary(dashboard, filter);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [selection, setSelection] = useState<SelectionState>(emptySelection);
  const selectedIds = selection.selected;
  const [dialog, setDialog] = useState<"create" | "add" | null>(null);
  const [name, setName] = useState("");
  const [tags, setTags] = useState<string[]>([]);
  const [groups, setGroups] = useState<GroupSummaryDto[]>([]);
  const [groupId, setGroupId] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const filterPane = usePaneWidth(FILTER_PANE);
  const [tileSize, , setTileSize] = usePersistentNumber(TILE_SIZE.key, TILE_SIZE.fallback, TILE_SIZE.min, TILE_SIZE.max);

  useEffect(() => {
    const timer = setTimeout(() => setFilter((current) => current.query === (searchText.trim() || null)
      ? current : { ...current, query: searchText.trim() || null }), 250);
    return () => clearTimeout(timer);
  }, [searchText]);

  useEffect(() => onFilterChange(filter), [filter, onFilterChange]);

  useEffect(() => {
    const request = ++facetGeneration.current;
    const filterChanged = previousFacetFilter.current !== filter;
    previousFacetFilter.current = filter;
    if (filterChanged) setFacetsPending(true);
    // Fresh counts were just announced; fetch them without waiting.
    const ready = previousFacetsReady.current !== facetsReady;
    previousFacetsReady.current = facetsReady;
    const wait = filterChanged ? 250 : ready ? 0
      : Math.max(0, lastFacetRead.current + REREAD_INTERVAL_MS - Date.now());
    const timer = setTimeout(() => {
      lastFacetRead.current = Date.now();
      void api.facets(filter).then((result) => {
        if (request === facetGeneration.current) { setFacets(result); setFacetError(null); setFacetsPending(false); }
      }, (reason: unknown) => {
        if (request === facetGeneration.current) { setFacetError(errorMessage(reason)); setFacetsPending(false); }
      });
    }, wait);
    return () => clearTimeout(timer);
  }, [filter, dashboard, facetsReady]);

  useEffect(() => {
    const unlisten = onFacetsReady(() => setFacetsReady((tick) => tick + 1));
    return () => { void unlisten.then((stop) => stop()); };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && dialog === null)
        setSelection(emptySelection());
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [dialog]);

  const toggle = useCallback((id: string, modifiers: SelectModifiers) => {
    setSelection((current) => applyClick(current, assets.map((asset) => asset.id), id,
      { shift: modifiers.shiftKey }));
  }, [assets]);

  const processed = filter.kind === "processed";
  const imageCount = dashboard === null ? null : processed ? dashboard.processedImages
    : filter.kind === "raw" ? dashboard.uniqueImages - dashboard.processedImages : dashboard.uniqueImages;
  const chips = filterChips(filter, facets, groupName);
  const clearSelection = () => setSelection(emptySelection());
  const openAdd = async () => {
    setDialog("add"); setFormError(null);
    try {
      const all: GroupSummaryDto[] = [];
      let after = null;
      do { const page = await api.groups(after); all.push(...page.groups); after = page.next; } while (after !== null);
      setGroups(all); setGroupId(all[0]?.id ?? "");
    } catch (reason) { setFormError(errorMessage(reason)); }
  };
  const submit = async () => {
    const trimmed = name.trim();
    if (dialog === "create" && (!trimmed || trimmed.length > 120)) {
      setFormError(t.invalidName); return;
    }
    setPending(true); setFormError(null);
    try {
      const assetIds = [...selectedIds];
      if (dialog === "create") {
        const id = await api.createGroup(trimmed, assetIds, tags);
        showToast({ message: t.groupCreated, action: { label: t.openGroup, onClick: () => onOpenGroup(id) } });
      } else if (groupId) {
        await api.addToGroup(groupId, assetIds);
        showToast({ message: t.addedToGroup, action: { label: t.openGroup, onClick: () => onOpenGroup(groupId) } });
      }
      clearSelection(); setDialog(null); setName(""); setTags([]);
    } catch (reason) { setFormError(errorMessage(reason)); }
    finally { setPending(false); }
  };

  return <div className="library">
    <div className="pane-wrap" style={{ width: filterPane.width }}>
      <FilterPanel filter={filter} facets={facets} error={facetError} busy={facetsPending}
        onToggle={(field, value) => setFilter((current) => toggleFilterValue(current, field, value))} />
      <ResizeHandle label={t.resizeFilters} side="end" {...filterPane.handleProps} />
    </div>
    <div className="library-main">
      <header className="page-header"><h1>{processed ? t.processed : t.library}</h1>
        {dashboard && imageCount !== null && <span className="muted">
          {t.summary(imageCount, processed ? null : dashboard.duplicateCopies)}</span>}</header>
      <div className="search-bar"><input type="search" aria-label={t.search}
        placeholder={t.searchPlaceholder} value={searchText}
        onChange={(event) => setSearchText(event.target.value)} />
        {((dashboard?.orphanedImages ?? 0) > 0 || filter.includeOrphaned) && <label className="toggle-field"
          title={t.orphansHelp}>
          <input type="checkbox" checked={filter.includeOrphaned}
            onChange={(event) => { const includeOrphaned = event.target.checked;
              setFilter((current) => ({ ...current, includeOrphaned })); }} />
          {t.showOrphans}{dashboard && dashboard.orphanedImages > 0 && <span className="muted">
            ({formatCount(dashboard.orphanedImages)})</span>}
        </label>}
        <label className="tile-size" title={t.thumbnailSize}>
          <input type="range" aria-label={t.thumbnailSize} min={TILE_SIZE.min} max={TILE_SIZE.max}
            step={TILE_SIZE.step} value={tileSize} onChange={(event) => setTileSize(Number(event.target.value))} />
        </label>
        {assets.length > 0 && <button className="select-loaded" type="button" onClick={() =>
          setSelection({ ...emptySelection(), selected: new Set(assets.map((asset) => asset.id)) })}>{t.selectLoaded}</button>}</div>
      {chips.length > 0 && <div className="filter-chips" aria-label={t.activeFilters}>{chips.map((chip) =>
        <button key={chip.key} type="button" aria-label={t.removeFilter(chip.label)} onClick={() => {
          if (chip.field === "query") { setSearchText(""); setFilter((current) => ({ ...current, query: null })); }
          else if (chip.field === "groupId") setFilter((current) => ({ ...current, groupId: null }));
          else if (chip.field === "includeOrphaned") setFilter((current) => ({ ...current, includeOrphaned: false }));
          else setFilter((current) => toggleFilterValue(current, chip.field as FilterField, chip.value));
        }}>{chip.label} ×</button>)}<button type="button" onClick={() => {
          setFilter(emptyFilter(filter.kind)); setSearchText("");
        }}>{t.clearAll}</button>
        <button type="button" className="chip-action" disabled={analyzing}
          onClick={() => void analyze({ kind: "filter", filter })}>{t.analyzeMatching}</button></div>}
      {selectedIds.size > 0 && <div className="selection-bar" aria-label={t.selectionActions}>
        <strong>{t.selected(selectedIds.size)}</strong>
        <button type="button" onClick={() => { setDialog("create"); setFormError(null); }}>{t.createGroup}</button>
        <button type="button" onClick={() => void openAdd()}>{t.addToGroup}</button>
        <button type="button" disabled={analyzing} onClick={() => void analyze({
          kind: "assets", assetIds: [...selectedIds],
        }).then((queued) => { if (queued) clearSelection(); })}>{t.analyze}</button>
        <button type="button" onClick={clearSelection}>{t.clear}</button>
      </div>}
      {dashboard && dashboard.offlineSources > 0 && <p className="notice warn-notice" role="status">
        {t.offlineNotice(dashboard.offlineSources)}{" "}
        <button type="button" className="link-button" onClick={onOpenFolders}>{t.manageFolders}</button>
      </p>}
      {error && <p className="notice" role="alert">{error}</p>}
      <AssetGrid assets={assets} total={total} hasMore={hasMore} loadMore={loadMore}
        onVisibleRange={onVisibleRange} activeId={activeId}
        onOpen={setActiveId} selectedIds={selectedIds} onToggleSelect={toggle}
        onMarqueeSelect={(selected) => setSelection({ ...emptySelection(), selected })}
        resetKey={filter} tileSize={tileSize}
        contextMenu={(asset) => assetMenuItems({
          asset, selectedIds, analyzing, onOpen: setActiveId, analyze, onSelectionAnalyzed: clearSelection, openIn,
        })}
        empty={loading || error || !isFilterEmpty(filter) ? <p className="muted">{loading ? t.loading
          : error ? t.loadFailed : t.noMatches}</p>
          : processed ? <div className="empty">
            <h2>{t.noProcessed}</h2>
            <p>{t.processedHelp}</p>
            <div className="empty-actions">
              <button type="button" onClick={onOpenFolders}>{t.manageFolders}</button>
            </div>
          </div>
          : <div className="empty">
            <h2>{t.emptyLibrary}</h2>
            <p>{t.emptyHelp}</p>
            <div className="empty-actions">
              <button type="button" onClick={onOpenFolders}>{t.addFolder}</button>
              {dashboard && dashboard.orphanedImages > 0 && <button type="button"
                onClick={() => setFilter((current) => ({ ...current, includeOrphaned: true }))}>
                {t.viewOrphans(dashboard.orphanedImages)}</button>}
            </div>
          </div>} />
    </div>
    {activeId && <AssetPanel assetId={activeId} version={dashboard} onClose={() => setActiveId(null)}
      navigation={{ ids: assets.map((asset) => asset.id), total, hasMore, loadMore, onOpen: setActiveId }} />}
    {dialog && <Dialog title={dialog === "create" ? t.createGroup : t.addToGroup}
      onClose={() => { if (!pending) setDialog(null); }}>
      {dialog === "create" ? <><label className="form-field">{t.name}
        <input aria-label={t.groupName} value={name} maxLength={120} onChange={(event) => setName(event.target.value)} />
      </label><label className="form-field">{t.manualTags}<TagInput value={tags} onChange={setTags}
        suggest={api.keywords} maxCount={50} label={t.addGroupTag} /></label></> :
        <label className="form-field">{t.group}<select aria-label={t.chooseGroup} value={groupId}
          onChange={(event) => setGroupId(event.target.value)}>{groups.map((group) =>
            <option key={group.id} value={group.id}>{group.name}</option>)}</select></label>}
      {formError && <p role="alert" className="form-error">{formError}</p>}
      {dialog === "add" && groups.length === 0 && !formError && <p>{t.noGroups}</p>}
      <div className="dialog-actions"><button type="button" onClick={() => setDialog(null)} disabled={pending}>{t.cancel}</button>
        <button type="button" className="primary" onClick={() => void submit()}
          disabled={pending || (dialog === "create" ? !name.trim() : !groupId)}>
          {pending ? t.saving : dialog === "create" ? t.createGroup : t.addToGroup}</button></div>
    </Dialog>}
  </div>;
}
