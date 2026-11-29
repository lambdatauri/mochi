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
import { activeLanguage, defineMessages, LOCALES, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    title: "On this day",
    back: "← On this day",
    thisYear: "This year",
    day: "Day",
    today: "Today",
    loading: "Looking for photos…",
    emptyHint: "Photos appear here once their previews have been made, which reads the date they were taken.",
    openDetails: "Open details",
    noPhotos: "No photos.",
    photoCount: (n: number) => plural(n, "photo"),
    yearsAgo: (n: number) => `${plural(n, "year")} ago`,
    intro: (date: string) => `Photos taken on ${date} in every year.`,
    dateOption: (day: number, month: string, today: boolean) => `${day} ${month}${today ? " (today)" : ""}`,
    yearDate: (date: string, year: number) => `${date}, ${year}`,
    emptyTitle: (date: string) => `No photos on ${date}`,
    total: (photos: string, years: number) => `${photos} across ${plural(years, "year")}.`,
    openPhoto: (year: number) => `Open photo from ${year}`,
    showAll: (n: number) => `Show all ${plural(n, "photo")}`,
  },
  es: {
    title: "Un día como hoy",
    back: "← Un día como hoy",
    thisYear: "Este año",
    day: "Día",
    today: "Hoy",
    loading: "Buscando fotos…",
    emptyHint: "Las fotos aparecen aquí cuando se generan sus vistas previas y se lee la fecha de captura.",
    openDetails: "Abrir detalles",
    noPhotos: "No hay fotos.",
    photoCount: (n: number) => plural(n, "foto"),
    yearsAgo: (n: number) => `Hace ${plural(n, "año")}`,
    intro: (date: string) => `Fotos tomadas el ${date} de cada año.`,
    dateOption: (day: number, month: string, today: boolean) => `${day} de ${month}${today ? " (hoy)" : ""}`,
    yearDate: (date: string, year: number) => `${date} de ${year}`,
    emptyTitle: (date: string) => `No hay fotos del ${date}`,
    total: (photos: string, years: number) => `${photos} en ${plural(years, "año")}.`,
    openPhoto: (year: number) => `Abrir foto de ${year}`,
    showAll: (n: number) => `Mostrar las ${plural(n, "foto")}`,
  },
});

/** Thumbnails shown per year before "Show all". */
export const YEAR_PREVIEW = 12;

const monthName = (month: number) =>
  new Date(2000, month - 1, 1).toLocaleDateString(LOCALES[activeLanguage()], { month: "long" });

/** "28 November" in the user's locale. */
export function dayLabel(month: number, day: number): string {
  return new Date(2000, month - 1, day).toLocaleDateString(LOCALES[activeLanguage()], {
    month: "long", day: "numeric",
  });
}

/** t.thisYear, "1 year ago", "5 years ago". */
export function yearsAgo(year: number, currentYear: number): string {
  const ago = currentYear - year;
  const t = messages[activeLanguage()];
  return ago <= 0 ? t.thisYear : t.yearsAgo(ago);
}

function daysInMonth(year: number, month: number): number {
  return new Date(year, month, 0).getDate();
}

export function OnThisDayView({ today = () => new Date() }: { today?: () => Date }) {
  const t = useMessages(messages);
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

  if (expanded) return <YearDetail year={expanded} label={t.yearDate(dayLabel(month, day), expanded.year)}
    openIn={openIn} onBack={() => setExpanded(null)} />;

  const todayDay = now.getDate();
  const years = result?.years ?? [];
  const total = years.reduce((sum, year) => sum + year.assetIds.length, 0);
  return <div className="library group-detail">
    <div className="library-main on-this-day">
      <header className="group-header">
        <div>
          <h1>{t.title}</h1>
          <p className="muted">{t.intro(dayLabel(month, day))}</p>
        </div>
        <div className="group-actions">
          <label className="inline-field">{t.day}
            <select value={day} onChange={(event) => { setActive(null); setDay(Number(event.target.value)); }}>
              {Array.from({ length: daysInMonth(currentYear, month) }, (_, index) => index + 1).map((value) =>
                <option key={value} value={value}>
                  {t.dateOption(value, monthName(month), value === todayDay)}
                </option>)}
            </select>
          </label>
          {day !== todayDay && <button type="button" onClick={() => { setActive(null); setDay(todayDay); }}>{t.today}</button>}
        </div>
      </header>
      {error && <p role="alert" className="notice">{error}</p>}
      {loading && result === null ? <p className="muted">{t.loading}</p> : years.length === 0 ?
        <div className="empty"><h2>{t.emptyTitle(dayLabel(month, day))}</h2>
          <p>{t.emptyHint}</p></div> :
        <>
          <p className="muted">{t.total(t.photoCount(total), years.length)}</p>
          {years.map((year) => <section key={year.year} className="day-year" aria-label={String(year.year)}>
            <h2>{year.year} <span className="muted">
              · {yearsAgo(year.year, currentYear)} · {t.photoCount(year.assetIds.length)}
            </span></h2>
            <div className="day-strip">
              {year.assetIds.slice(0, YEAR_PREVIEW).map((id) =>
                <button key={id} type="button" className={active?.id === id ? "day-thumb active" : "day-thumb"}
                  aria-label={t.openPhoto(year.year)}
                  onClick={() => setActive({ id, ids: year.assetIds })}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    const tile = event.currentTarget.getBoundingClientRect();
                    const fromKeyboard = event.clientX === 0 && event.clientY === 0;
                    setMenu({
                      x: fromKeyboard ? tile.left + tile.width / 2 : event.clientX,
                      y: fromKeyboard ? tile.top + tile.height / 2 : event.clientY,
                      items: [{ label: t.openDetails, onSelect: () => setActive({ id, ids: year.assetIds }) },
                        ...openIn([id])],
                    });
                  }}>
                  <img src={imageUrl("thumb", id)} alt="" loading="lazy" />
                </button>)}
            </div>
            {year.assetIds.length > YEAR_PREVIEW &&
              <button type="button" className="link-button" onClick={() => { setActive(null); setExpanded(year); }}>
                {t.showAll(year.assetIds.length)}</button>}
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
  const t = useMessages(messages);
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
      <button className="back-button" type="button" onClick={onBack}>{t.back}</button>
      <header className="group-header"><div>
        <h1>{label}</h1>
        <span className="muted">{t.photoCount(year.assetIds.length)}</span>
      </div></header>
      {error && <p role="alert" className="notice">{error}</p>}
      <AssetGrid assets={assets} total={year.assetIds.length} hasMore={hasMore} loadMore={loadMore}
        activeId={activeId} onOpen={setActiveId} empty={<p className="muted">{t.noPhotos}</p>}
        contextMenu={(asset) => [{ label: t.openDetails, onSelect: () => setActiveId(asset.id) },
          ...openIn([asset.id])]} />
    </div>
    {activeId && <AssetPanel assetId={activeId} version={year} onClose={() => setActiveId(null)}
      navigation={{ ids: assets.map((asset) => asset.id), total: year.assetIds.length, hasMore, loadMore,
        onOpen: setActiveId }} />}
  </div>;
}
