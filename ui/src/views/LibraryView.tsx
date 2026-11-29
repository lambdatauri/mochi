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

const REREAD_INTERVAL_MS = 1500;

const monthNames = new Intl.DateTimeFormat(undefined, { month: "long", timeZone: "UTC" });

/** "2026-03" as the month name, shown under its year. */
const monthLabel = (id: string) => {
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
  const [expandedYears, setExpandedYears] = useState<number[]>([]);
  const [tagSearch, setTagSearch] = useState("");
  const [showMore, setShowMore] = useState(false);
  const tags = facets?.tags.filter((tag) => tag.label.toLocaleLowerCase().includes(tagSearch.toLocaleLowerCase())) ?? [];
  const years = [...(facets?.years ?? []).filter((year) => year.count > 0 || filter.years.includes(Number(year.id))),
    ...filter.years.filter((year) => !(facets?.years ?? []).some((item) => item.id === String(year)))
      .map((year) => ({ id: String(year), label: String(year), count: 0 }))];
  return <details className={busy ? "filter-panel updating" : "filter-panel"} aria-busy={busy} open>
    <summary>Filters</summary>
    {error && <p role="alert" className="notice">{error}</p>}
    {!facets && !error && <p className="muted">Loading filters…</p>}
    {years.length > 0 && <section className="facet"><h3>Date</h3>{years.map((year) => {
      const number = Number(year.id);
      const checked = filter.years.includes(number);
      const expanded = expandedYears.includes(number) || filter.months.some((month) => month.startsWith(`${year.id}-`));
      return <div key={year.id}>
        <div className="facet-year"><label className={year.count === 0 ? "facet-value zero" : "facet-value"}>
          <input type="checkbox" checked={checked} onChange={() => onToggle("years", number)} />
          <span>{year.label}</span><span className="muted">{year.count}</span>
        </label><button type="button" aria-label={`${expanded ? "Collapse" : "Expand"} ${year.label}`}
          aria-expanded={expanded} onClick={() => setExpandedYears((current) => expanded
            ? current.filter((item) => item !== number) : [...current, number])}>{expanded ? "−" : "+"}</button></div>
        {expanded && <div className="facet-months"><Facet title="Months" values={(facets?.months ?? [])
          .filter((month) => month.id.startsWith(`${year.id}-`))
          .map((month) => ({ ...month, label: monthLabel(month.id) }))}
          field="months" filter={filter} onToggle={onToggle} /></div>}
      </div>;
    })}</section>}
    {offers(facets?.cameraModels, filter.cameraModels) || offers(facets?.lenses, filter.lenses)
      ? <h3 className="filter-section-title">Camera</h3> : null}
    <Facet title="Models" values={facets?.cameraModels ?? []} field="cameraModels" filter={filter} onToggle={onToggle} />
    <Facet title="Lenses" values={facets?.lenses ?? []} field="lenses" filter={filter} onToggle={onToggle} />
    {offers(facets?.iso, filter.iso) || offers(facets?.apertures, filter.apertures)
      || offers(facets?.focalLengths, filter.focalLengths)
      ? <h3 className="filter-section-title">Exposure</h3> : null}
    <Facet title="ISO" values={facets?.iso ?? []} field="iso" filter={filter} onToggle={onToggle} />
    <Facet title="Aperture" values={facets?.apertures ?? []} field="apertures" filter={filter} onToggle={onToggle} />
    <Facet title="Focal length" values={facets?.focalLengths ?? []} field="focalLengths" filter={filter} onToggle={onToggle} />
    {((facets?.tags.length ?? 0) > 0 || filter.keywordIds.length > 0) &&
    <Facet title="Tags" values={showMore || tagSearch ? tags : tags.slice(0, 10)} field="keywordIds" filter={filter} onToggle={onToggle}>
      <input type="search" aria-label="Filter tags" placeholder="Find tags" value={tagSearch}
        onChange={(event) => setTagSearch(event.target.value)} />
      {!tagSearch && tags.length > 10 && <button type="button" onClick={() => setShowMore(!showMore)}>
        {showMore ? "Show less" : "Show more"}</button>}
    </Facet>}
    <Facet title="Categories" values={facets?.categories ?? []} field="categories" filter={filter} onToggle={onToggle} />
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
  const chips = useMemo(() => filterChips(filter, facets, groupName), [filter, facets, groupName]);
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
      setFormError("Name must be 1–120 characters."); return;
    }
    setPending(true); setFormError(null);
    try {
      const assetIds = [...selectedIds];
      if (dialog === "create") {
        const id = await api.createGroup(trimmed, assetIds, tags);
        showToast({ message: "Group created", action: { label: "Open group", onClick: () => onOpenGroup(id) } });
      } else if (groupId) {
        await api.addToGroup(groupId, assetIds);
        showToast({ message: "Added to group", action: { label: "Open group", onClick: () => onOpenGroup(groupId) } });
      }
      clearSelection(); setDialog(null); setName(""); setTags([]);
    } catch (reason) { setFormError(errorMessage(reason)); }
    finally { setPending(false); }
  };

  return <div className="library">
    <div className="pane-wrap" style={{ width: filterPane.width }}>
      <FilterPanel filter={filter} facets={facets} error={facetError} busy={facetsPending}
        onToggle={(field, value) => setFilter((current) => toggleFilterValue(current, field, value))} />
      <ResizeHandle label="Resize filters" side="end" {...filterPane.handleProps} />
    </div>
    <div className="library-main">
      <header className="page-header"><h1>{processed ? "Processed" : "Library"}</h1>
        {dashboard && imageCount !== null && <span className="muted">
          {plural(imageCount, "image")}{processed ? "" : ` · ${plural(dashboard.duplicateCopies, "duplicate")}`} · newest capture first</span>}</header>
      <div className="search-bar"><input type="search" aria-label="Search library"
        placeholder="Search descriptions, tags, categories, names, folders" value={searchText}
        onChange={(event) => setSearchText(event.target.value)} />
        {((dashboard?.orphanedImages ?? 0) > 0 || filter.includeOrphaned) && <label className="toggle-field"
          title="Orphaned files are indexed images whose original folder is no longer available.">
          <input type="checkbox" checked={filter.includeOrphaned}
            onChange={(event) => { const includeOrphaned = event.target.checked;
              setFilter((current) => ({ ...current, includeOrphaned })); }} />
          Show orphaned files{dashboard && dashboard.orphanedImages > 0 && <span className="muted">
            ({dashboard.orphanedImages})</span>}
        </label>}
        <label className="tile-size" title="Thumbnail size">
          <input type="range" aria-label="Thumbnail size" min={TILE_SIZE.min} max={TILE_SIZE.max}
            step={TILE_SIZE.step} value={tileSize} onChange={(event) => setTileSize(Number(event.target.value))} />
        </label>
        {assets.length > 0 && <button className="select-loaded" type="button" onClick={() =>
          setSelection({ ...emptySelection(), selected: new Set(assets.map((asset) => asset.id)) })}>Select all loaded</button>}</div>
      {chips.length > 0 && <div className="filter-chips" aria-label="Active filters">{chips.map((chip) =>
        <button key={chip.key} type="button" aria-label={`Remove ${chip.label}`} onClick={() => {
          if (chip.field === "query") { setSearchText(""); setFilter((current) => ({ ...current, query: null })); }
          else if (chip.field === "groupId") setFilter((current) => ({ ...current, groupId: null }));
          else if (chip.field === "includeOrphaned") setFilter((current) => ({ ...current, includeOrphaned: false }));
          else setFilter((current) => toggleFilterValue(current, chip.field as FilterField, chip.value));
        }}>{chip.label} ×</button>)}<button type="button" onClick={() => {
          setFilter(emptyFilter(filter.kind)); setSearchText("");
        }}>Clear all</button>
        <button type="button" className="chip-action" disabled={analyzing}
          onClick={() => void analyze({ kind: "filter", filter })}>Analyze matching images</button></div>}
      {selectedIds.size > 0 && <div className="selection-bar" aria-label="Selection actions">
        <strong>{selectedIds.size} selected</strong>
        <button type="button" onClick={() => { setDialog("create"); setFormError(null); }}>Create group</button>
        <button type="button" onClick={() => void openAdd()}>Add to group</button>
        <button type="button" disabled={analyzing} onClick={() => void analyze({
          kind: "assets", assetIds: [...selectedIds],
        }).then((queued) => { if (queued) clearSelection(); })}>Analyze</button>
        <button type="button" onClick={clearSelection}>Clear</button>
      </div>}
      {dashboard && dashboard.offlineSources > 0 && <p className="notice warn-notice" role="status">
        {plural(dashboard.offlineSources, "folder")} {dashboard.offlineSources === 1 ? "is" : "are"} offline,
        so {dashboard.offlineSources === 1 ? "its" : "their"} images show saved previews only and are not
        indexed until the disk is back.{" "}
        <button type="button" className="link-button" onClick={onOpenFolders}>Manage folders</button>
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
        empty={loading || error || !isFilterEmpty(filter) ? <p className="muted">{loading ? "Loading…"
          : error ? "Images could not be loaded." : "No images match your filters."}</p>
          : processed ? <div className="empty">
            <h2>No processed images yet</h2>
            <p>TIFF files (.tif, .tiff) in your folders appear here, newest capture first.</p>
            <div className="empty-actions">
              <button type="button" onClick={onOpenFolders}>Manage folders</button>
            </div>
          </div>
          : <div className="empty">
            <h2>Your library is empty</h2>
            <p>Add a photo folder and Mochi will index its images here.</p>
            <div className="empty-actions">
              <button type="button" onClick={onOpenFolders}>Add folder</button>
              {dashboard && dashboard.orphanedImages > 0 && <button type="button"
                onClick={() => setFilter((current) => ({ ...current, includeOrphaned: true }))}>
                View orphaned files ({formatCount(dashboard.orphanedImages)})</button>}
            </div>
          </div>} />
    </div>
    {activeId && <AssetPanel assetId={activeId} version={dashboard} onClose={() => setActiveId(null)}
      navigation={{ ids: assets.map((asset) => asset.id), total, hasMore, loadMore, onOpen: setActiveId }} />}
    {dialog && <Dialog title={dialog === "create" ? "Create group" : "Add to group"} onClose={() => { if (!pending) setDialog(null); }}>
      {dialog === "create" ? <><label className="form-field">Name
        <input aria-label="Group name" value={name} maxLength={120} onChange={(event) => setName(event.target.value)} />
      </label><label className="form-field">Manual tags<TagInput value={tags} onChange={setTags}
        suggest={api.keywords} maxCount={50} label="Add group tag" /></label></> :
        <label className="form-field">Group<select aria-label="Choose group" value={groupId}
          onChange={(event) => setGroupId(event.target.value)}>{groups.map((group) =>
            <option key={group.id} value={group.id}>{group.name}</option>)}</select></label>}
      {formError && <p role="alert" className="form-error">{formError}</p>}
      {dialog === "add" && groups.length === 0 && !formError && <p>No groups yet. Create one from this selection.</p>}
      <div className="dialog-actions"><button type="button" onClick={() => setDialog(null)} disabled={pending}>Cancel</button>
        <button type="button" className="primary" onClick={() => void submit()}
          disabled={pending || (dialog === "create" ? !name.trim() : !groupId)}>
          {pending ? "Saving…" : dialog === "create" ? "Create group" : "Add to group"}</button></div>
    </Dialog>}
  </div>;
}
