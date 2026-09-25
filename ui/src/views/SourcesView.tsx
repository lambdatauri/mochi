import { useCallback, useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { SourceDto } from "../bindings/SourceDto";
import { plural } from "../format";

export function SourcesView({ dashboard }: { dashboard: DashboardDto | null }) {
  const [sources, setSources] = useState<SourceDto[]>([]);
  const [message, setMessage] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);

  const reload = useCallback(() => {
    void api.sources().then(setSources, (error: unknown) => setMessage(errorMessage(error)));
  }, []);
  // Counts change while indexing runs; the dashboard event drives a refresh.
  useEffect(reload, [reload, dashboard]);

  const add = async () => {
    setAdding(true);
    setMessage(null);
    try {
      const added = await api.addSource();
      if (added !== null && !added.created) setMessage("That folder is already in the library; rescanning it.");
      reload();
    } catch (error) {
      setMessage(errorMessage(error));
    } finally {
      setAdding(false);
    }
  };

  return (
    <section className="page">
      <div className="page-header">
        <h1>Folders</h1>
        <button type="button" className="primary" onClick={() => void add()} disabled={adding}>
          Add folder…
        </button>
      </div>
      {message !== null && (
        <p className="notice" role="status">
          {message}
        </p>
      )}
      {sources.length === 0 ? (
        <div className="empty">
          <h2>Add your photo folders</h2>
          <p>
            Loupe indexes RAW and DNG files in the folders you choose. It reads your originals but
            never changes them, and everything stays on this computer.
          </p>
          <p className="muted">
            Lightroom keywords are read from XMP sidecars. Enable “Automatically write changes into
            XMP” in Lightroom Classic if your keywords live only in the catalog.
          </p>
        </div>
      ) : (
        <ul className="sources">
          {sources.map((source) => (
            <li key={source.id} className="source">
              <div>
                <div className="source-path">{source.displayPath}</div>
                <div className="muted">
                  {source.online ? "" : "Offline · "}
                  {source.scanned ? plural(source.fileCopies, "file") : "Scanning…"}
                </div>
              </div>
              <button type="button" onClick={() => void api.rescan(source.id).then(reload)}>
                Rescan
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
