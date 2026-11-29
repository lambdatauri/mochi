import { useState, type CSSProperties } from "react";

import {
  formatCompactCount, formatCount, formatHashing, formatIndexing, indexingActive,
} from "./format";
import type { DashboardDto } from "./bindings/DashboardDto";
import { ToastProvider } from "./components/Toast";
import { LibraryImportNotice } from "./LibraryImportNotice";
import { LegacyFoldersPrompt } from "./components/LegacyFoldersPrompt";
import { ResizeHandle } from "./components/ResizeHandle";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";
import { emptyFilter } from "./filters";
import { defineMessages, useMessages } from "./i18n";
import { isBusy, useDashboard } from "./useDashboard";
import { NAV_COLLAPSED_KEY, NAV_PANE, NAV_RAIL_WIDTH, usePaneWidth } from "./layout";
import { usePersistentBoolean } from "./usePersistentState";
import { ActivityView } from "./views/ActivityView";
import { DuplicatesView } from "./views/DuplicatesView";
import { GroupsView } from "./views/GroupsView";
import { LibraryView } from "./views/LibraryView";
import { OnThisDayView } from "./views/OnThisDayView";
import { SequencesView } from "./views/SequencesView";
import { SettingsView } from "./views/SettingsView";
import { SourcesView } from "./views/SourcesView";

type Section = "library" | "processed" | "onThisDay" | "groups" | "sequences" | "duplicates" | "sources" | "activity" | "settings";

const messages = defineMessages({
  en: {
    sections: {
      library: "Library", processed: "Processed", onThisDay: "On this day", groups: "Groups",
      sequences: "Sequences", duplicates: "Duplicates", sources: "Folders", activity: "Activity",
      settings: "Settings",
    } satisfies Record<Section, string>,
    sectionsLabel: "Sections",
    categorizationPaused: "Categorization paused",
    categorizing: (left: string) => `Categorizing · ${left} left`,
    indexing: "Indexing…",
    indexingPaused: "Indexing paused",
    images: (count: string) => `${count} images`,
    expandSidebar: "Expand sidebar",
    collapseSidebar: "Collapse sidebar",
    resizeSidebar: "Resize sidebar",
  },
  es: {
    sections: {
      library: "Biblioteca", processed: "Procesadas", onThisDay: "Un día como hoy", groups: "Grupos",
      sequences: "Secuencias", duplicates: "Duplicados", sources: "Carpetas", activity: "Actividad",
      settings: "Ajustes",
    },
    sectionsLabel: "Secciones",
    categorizationPaused: "Categorización en pausa",
    categorizing: (left: string) => `Categorizando · faltan ${left}`,
    indexing: "Indexando…",
    indexingPaused: "Indexación en pausa",
    images: (count: string) => `${count} imágenes`,
    expandSidebar: "Expandir barra lateral",
    collapseSidebar: "Contraer barra lateral",
    resizeSidebar: "Cambiar tamaño de la barra lateral",
  },
});

const SECTIONS: Section[] = [
  "library", "processed", "onThisDay", "groups", "sequences", "duplicates", "sources", "activity",
];

function NavIcon({ section }: { section: Section }) {
  const paths: Record<Section, React.ReactNode> = {
    library: <><rect x="3" y="3" width="18" height="18" rx="2" /><circle cx="8" cy="8" r="1" /><path d="m3 17 5-5 4 4 3-3 6 6" /></>,
    processed: <><rect x="3" y="3" width="18" height="18" rx="2" /><path d="m3 17 5-5 4 4 3-3 6 6" /><path d="M15 3.5v5 M12.5 6h5" /></>,
    onThisDay: <><rect x="3" y="5" width="18" height="16" rx="2" /><path d="M3 10h18 M8 3v4 M16 3v4" /><circle cx="12" cy="15.5" r="1.6" /></>,
    groups: <><rect x="3" y="4" width="8" height="7" rx="1" /><rect x="13" y="4" width="8" height="7" rx="1" /><rect x="3" y="13" width="8" height="7" rx="1" /><rect x="13" y="13" width="8" height="7" rx="1" /></>,
    sequences: <><rect x="2" y="7" width="5" height="10" rx="1" /><rect x="9.5" y="7" width="5" height="10" rx="1" /><rect x="17" y="7" width="5" height="10" rx="1" /><path d="M2 20h20" /></>,
    duplicates: <><rect x="8" y="8" width="13" height="13" rx="2" /><path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3" /></>,
    sources: <path d="M3 7h7l2 2h9v10H3z M3 7V5h8l2 2" />,
    activity: <><path d="M3 12h4l2-5 4 10 2-5h6" /></>,
    settings: <><circle cx="12" cy="12" r="3" /><path d="M12 2v3 M12 19v3 M2 12h3 M19 12h3 M4.9 4.9 7 7 M17 17l2.1 2.1 M19.1 4.9 17 7 M7 17l-2.1 2.1" /></>,
  };
  return <svg className="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {paths[section]}
  </svg>;
}

function ChevronIcon({ collapsed }: { collapsed: boolean }) {
  return <svg className="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={collapsed ? "m9 6 6 6-6 6" : "m15 6-6 6 6 6"} />
  </svg>;
}

/** A one-line categorization status for the sidebar. */
function AnalysisFooter({ analysis }: { analysis: DashboardDto["analysis"] }) {
  const t = useMessages(messages);
  const remaining = analysis.queued + analysis.running;
  if (remaining === 0) return null;
  return <div className={analysis.paused ? "muted" : "working"}>
    {analysis.paused ? t.categorizationPaused : t.categorizing(formatCount(remaining))}
  </div>;
}

/** Scan and hash progress over the folders that are not paused. */
function IndexingFooter({ dashboard }: { dashboard: DashboardDto }) {
  const t = useMessages(messages);
  const { indexing } = dashboard;
  if (indexingActive(indexing)) {
    const hashing = formatHashing(dashboard.hashingSpeed, indexing);
    return <>
      <div className="working" role="status">{formatIndexing(indexing)}</div>
      {hashing !== null && <div className="muted">{hashing}</div>}
    </>;
  }
  if (isBusy(dashboard)) return <div className="working">{t.indexing}</div>;
  if (indexing.paused > 0) return <div className="muted">{t.indexingPaused}</div>;
  return null;
}

export function App() {
  const t = useMessages(messages);
  const dashboard = useDashboard();
  const [section, setSection] = useState<Section>("library");
  const [groupId, setGroupId] = useState<string | null>(null);
  const [sequenceId, setSequenceId] = useState<string | null>(null);
  // The Library's filter lives here so it survives navigation, and a clear in
  // the Library clears it here too. `opened` remounts the Library when another
  // view replaces the filter, such as Show in Library.
  const [library, setLibrary] = useState<{ filter: LibraryFilterDto; groupName?: string; opened: number }>(
    () => ({ filter: emptyFilter(), opened: 0 }));
  // The Processed section (ADR 0034) keeps its own filter, scoped to TIFF exports.
  const [processed, setProcessed] = useState<LibraryFilterDto>(() => emptyFilter("processed"));
  // A first launch with nothing indexed opens on folder onboarding. This runs
  // once, so the Library stays reachable afterwards and shows its empty state.
  const [landed, setLanded] = useState(false);
  if (!landed && dashboard !== null) {
    setLanded(true);
    if (dashboard.sources === 0 && dashboard.orphanedImages === 0) setSection("sources");
  }
  const nav = usePaneWidth(NAV_PANE);
  const [collapsed, setCollapsed] = usePersistentBoolean(NAV_COLLAPSED_KEY, false);
  const navItem = (id: Section) => {
    const label = t.sections[id];
    return <button
      key={id}
      type="button"
      className={id === section ? "nav-item active" : "nav-item"}
      aria-current={id === section ? "page" : undefined}
      aria-label={collapsed ? label : undefined}
      title={collapsed ? label : undefined}
      onClick={() => setSection(id)}
    >
      <NavIcon section={id} />{!collapsed && label}
    </button>;
  };

  return (
    <ToastProvider>
    <LibraryImportNotice onOpenFolders={() => setSection("sources")} />
    <div className={collapsed ? "shell nav-collapsed" : "shell"}
      style={{ "--nav-width": `${collapsed ? NAV_RAIL_WIDTH : nav.width}px` } as CSSProperties}>
      <nav className="sidebar" aria-label={t.sectionsLabel}>
        <div className="sidebar-header">
          <div className="brand">
            <img className="brand-mark" src="/mochi.svg" alt="" />{!collapsed && "Mochi"}
          </div>
          <button type="button" className="nav-toggle" aria-expanded={!collapsed}
            aria-label={collapsed ? t.expandSidebar : t.collapseSidebar}
            onClick={() => setCollapsed(!collapsed)}>
            <ChevronIcon collapsed={collapsed} />
          </button>
        </div>
        {SECTIONS.filter((id) => id !== "duplicates" || section === "duplicates"
          || (dashboard?.duplicateCopies ?? 0) > 0).map(navItem)}
        <div className="sidebar-footer">
          {dashboard !== null && (collapsed
            ? <div title={t.images(formatCount(dashboard.uniqueImages))}>{formatCompactCount(dashboard.uniqueImages)}</div>
            : <>
              <div>{t.images(formatCount(dashboard.uniqueImages))}</div>
              <IndexingFooter dashboard={dashboard} />
              <AnalysisFooter analysis={dashboard.analysis} />
            </>)}
        </div>
        {navItem("settings")}
        {!collapsed && <ResizeHandle label={t.resizeSidebar} side="end" {...nav.handleProps} />}
      </nav>
      <main className="content">
        {section === "library" && <LibraryView key={library.opened} dashboard={dashboard}
          initialFilter={library.filter} groupName={library.groupName}
          onFilterChange={(filter) => setLibrary((current) => current.filter === filter ? current
            : { ...current, filter })}
          onOpenGroup={(id) => { setGroupId(id); setSection("groups"); }}
          onOpenActivity={() => setSection("activity")}
          onOpenFolders={() => setSection("sources")} />}
        {section === "processed" && <LibraryView dashboard={dashboard} initialFilter={processed}
          onFilterChange={(filter) => setProcessed((current) => current === filter ? current : filter)}
          onOpenGroup={(id) => { setGroupId(id); setSection("groups"); }}
          onOpenActivity={() => setSection("activity")}
          onOpenFolders={() => setSection("sources")} />}
        {section === "onThisDay" && <OnThisDayView />}
        {section === "groups" && <GroupsView groupId={groupId} onOpenGroup={setGroupId}
          onOpenActivity={() => setSection("activity")}
          onShowInLibrary={(id, name) => {
            // A group can hold RAW and processed images alike.
            setLibrary((current) => ({ filter: { ...emptyFilter(null), groupId: id }, groupName: name,
              opened: current.opened + 1 }));
            setSection("library");
          }} />}
        {section === "sequences" && <SequencesView sequenceId={sequenceId} onOpenSequence={setSequenceId}
          onOpenGroup={(id) => { setGroupId(id); setSection("groups"); }} />}
        {section === "duplicates" && <DuplicatesView
          version={`${dashboard?.fileCopies ?? 0}/${dashboard?.duplicateCopies ?? 0}`} />}
        {section === "sources" && <SourcesView dashboard={dashboard} onShowOrphans={() => {
          setLibrary((current) => ({ filter: { ...emptyFilter(null), includeOrphaned: true },
            opened: current.opened + 1 }));
          setSection("library");
        }} />}
        {section === "activity" && <ActivityView dashboard={dashboard}
          onOpenLibrary={() => setSection("library")} />}
        {section === "settings" && <SettingsView />}
      </main>
      <LegacyFoldersPrompt />
    </div>
    </ToastProvider>
  );
}
