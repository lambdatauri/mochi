import { useCallback, useEffect, useRef, useState } from "react";

import { api, errorMessage, imageUrl, PAGE_SIZE } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import type { DayInYearDto } from "../bindings/DayInYearDto";
import type { OnThisDayDto } from "../bindings/OnThisDayDto";
import { AssetGrid } from "../components/AssetGrid";
import { ContextMenu, type ContextMenuItem } from "../components/ContextMenu";
import { plural } from "../format";
import { useOpenInEditor } from "../useOpenInEditor";
import { AssetPanel } from "./AssetPanel";

/** Thumbnails shown per year before "Show all". */
export const YEAR_PREVIEW = 12;

const monthName = (month: number) =>
  new Date(2000, month - 1, 1).toLocaleDateString(undefined, { month: "long" });

/** "28 November" in the user's locale. */
export function dayLabel(month: number, day: number): string {
  return new Date(2000, month - 1, day).toLocaleDateString(undefined, { month: "long", day: "numeric" });
}

/** "This year", "1 year ago", "5 years ago". */
export function yearsAgo(year: number, currentYear: number): string {
  const ago = currentYear - year;
  if (ago <= 0) return "This year";
  return ago === 1 ? "1 year ago" : `${ago} years ago`;
}

function daysInMonth(year: number, month: number): number {
  return new Date(year, month, 0).getDate();
}

export function OnThisDayView({ today = () => new Date() }: { today?: () => Date }) {
  const now = today();
  const [month] = useState(now.getMonth() + 1);
  const currentYear = now.getFullYear();
  const [day, setDay] = useState(now.getDate());
  const [result, setResult] = useState<OnThisDayDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState<{ id: string; ids: string[] } | null>(null);
  const [expanded, setExpanded] = useState<DayInYearDto | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(null);
  const openIn = useOpenInEditor();

  useEffect(() => {
    let current = true;
    queueMicrotask(() => { if (current) { setLoading(true); setError(null); } });
    api.onThisDay(month, day)
      .then((loaded) => { if (current) setResult(loaded); })
      .catch((reason: unknown) => { if (current) setError(errorMessage(reason)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [month, day]);

  if (expanded) return <YearDetail year={expanded} label={`${dayLabel(month, day)}, ${expanded.year}`}
    openIn={openIn} onBack={() => setExpanded(null)} />;

  const todayDay = now.getDate();
  const years = result?.years ?? [];
  const total = years.reduce((sum, year) => sum + year.assetIds.length, 0);
  return <div className="library group-detail">
    <div className="library-main on-this-day">
      <header className="group-header">
        <div>
          <h1>On this day</h1>
          <p className="muted">Photos taken on {dayLabel(month, day)} in every year.</p>
        </div>
        <div className="group-actions">
          <label className="inline-field">Day
            <select value={day} onChange={(event) => { setActive(null); setDay(Number(event.target.value)); }}>
              {Array.from({ length: daysInMonth(currentYear, month) }, (_, index) => index + 1).map((value) =>
                <option key={value} value={value}>{value} {monthName(month)}{value === todayDay ? " (today)" : ""}</option>)}
            </select>
          </label>
          {day !== todayDay && <button type="button" onClick={() => { setActive(null); setDay(todayDay); }}>Today</button>}
        </div>
      </header>
      {error && <p role="alert" className="notice">{error}</p>}
      {loading && result === null ? <p className="muted">Looking for photos…</p> : years.length === 0 ?
        <div className="empty"><h2>No photos on {dayLabel(month, day)}</h2>
          <p>Photos appear here once their previews have been made, which reads the date they were taken.</p></div> :
        <>
          <p className="muted">{plural(total, "photo")} across {plural(years.length, "year")}.</p>
          {years.map((year) => <section key={year.year} className="day-year" aria-label={String(year.year)}>
            <h2>{year.year} <span className="muted">· {yearsAgo(year.year, currentYear)} · {plural(year.assetIds.length, "photo")}</span></h2>
            <div className="day-strip">
              {year.assetIds.slice(0, YEAR_PREVIEW).map((id) =>
                <button key={id} type="button" className={active?.id === id ? "day-thumb active" : "day-thumb"}
                  aria-label={`Open photo from ${year.year}`}
                  onClick={() => setActive({ id, ids: year.assetIds })}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    const tile = event.currentTarget.getBoundingClientRect();
                    const fromKeyboard = event.clientX === 0 && event.clientY === 0;
                    setMenu({
                      x: fromKeyboard ? tile.left + tile.width / 2 : event.clientX,
                      y: fromKeyboard ? tile.top + tile.height / 2 : event.clientY,
                      items: [{ label: "Open details", onSelect: () => setActive({ id, ids: year.assetIds }) },
                        ...openIn([id])],
                    });
                  }}>
                  <img src={imageUrl("thumb", id)} alt="" loading="lazy" />
                </button>)}
            </div>
            {year.assetIds.length > YEAR_PREVIEW &&
              <button type="button" className="link-button" onClick={() => { setActive(null); setExpanded(year); }}>
                Show all {plural(year.assetIds.length, "photo")}</button>}
          </section>)}
        </>}
    </div>
    {menu && <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />}
    {active && <AssetPanel assetId={active.id} version={result} onClose={() => setActive(null)}
      navigation={{ ids: active.ids, total: active.ids.length, hasMore: false, loadMore: () => undefined,
        onOpen: (id) => setActive((current) => current && { ...current, id }) }} />}
  </div>;
}


/** Every photo of one year's day, in the regular grid. */
function YearDetail({ year, label, openIn, onBack }: {
  year: DayInYearDto; label: string; openIn: (ids: string[]) => ContextMenuItem[]; onBack: () => void;
}) {
  const [assets, setAssets] = useState<AssetTileDto[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const paging = useRef(false);

  useEffect(() => {
    let current = true;
    api.assetsById(year.assetIds.slice(0, PAGE_SIZE))
      .then((page) => { if (current) setAssets(page); })
      .catch((reason: unknown) => { if (current) setError(errorMessage(reason)); });
    return () => { current = false; };
  }, [year]);

  const loadMore = useCallback(() => {
    if (paging.current || assets.length === 0 || assets.length >= year.assetIds.length) return;
    paging.current = true;
    void api.assetsById(year.assetIds.slice(assets.length, assets.length + PAGE_SIZE))
      .then((page) => setAssets((current) => [...current, ...page]))
      .catch((reason: unknown) => setError(errorMessage(reason)))
      .finally(() => { paging.current = false; });
  }, [year, assets.length]);

  const hasMore = assets.length < year.assetIds.length;
  return <div className="library group-detail">
    <div className="library-main">
      <button className="back-button" type="button" onClick={onBack}>← On this day</button>
      <header className="group-header"><div>
        <h1>{label}</h1>
        <span className="muted">{plural(year.assetIds.length, "photo")}</span>
      </div></header>
      {error && <p role="alert" className="notice">{error}</p>}
      <AssetGrid assets={assets} total={year.assetIds.length} hasMore={hasMore} loadMore={loadMore}
        activeId={activeId} onOpen={setActiveId} empty={<p className="muted">No photos.</p>}
        contextMenu={(asset) => [{ label: "Open details", onSelect: () => setActiveId(asset.id) },
          ...openIn([asset.id])]} />
    </div>
    {activeId && <AssetPanel assetId={activeId} version={year} onClose={() => setActiveId(null)}
      navigation={{ ids: assets.map((asset) => asset.id), total: year.assetIds.length, hasMore, loadMore,
        onOpen: setActiveId }} />}
  </div>;
}
