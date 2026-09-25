import { useState } from "react";

import { formatCount } from "./format";
import { isBusy, useDashboard } from "./useDashboard";
import { ActivityView } from "./views/ActivityView";
import { LibraryView } from "./views/LibraryView";
import { SourcesView } from "./views/SourcesView";

type Section = "library" | "sources" | "activity";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "library", label: "Library" },
  { id: "sources", label: "Folders" },
  { id: "activity", label: "Activity" },
];

export function App() {
  const dashboard = useDashboard();
  const [section, setSection] = useState<Section>("library");
  const empty = dashboard !== null && dashboard.sources === 0;
  const active = empty ? "sources" : section;

  return (
    <div className="shell">
      <nav className="sidebar" aria-label="Sections">
        <div className="brand">Loupe</div>
        {SECTIONS.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            className={id === active ? "nav-item active" : "nav-item"}
            aria-current={id === active ? "page" : undefined}
            onClick={() => setSection(id)}
          >
            {label}
          </button>
        ))}
        <div className="sidebar-footer">
          {dashboard !== null && (
            <>
              <div>{formatCount(dashboard.uniqueImages)} images</div>
              {isBusy(dashboard) && <div className="working">Indexing…</div>}
            </>
          )}
        </div>
      </nav>
      <main className="content">
        {active === "library" && <LibraryView dashboard={dashboard} />}
        {active === "sources" && <SourcesView dashboard={dashboard} />}
        {active === "activity" && <ActivityView dashboard={dashboard} />}
      </main>
    </div>
  );
}
