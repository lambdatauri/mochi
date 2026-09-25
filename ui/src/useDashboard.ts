import { useEffect, useState } from "react";

import { api, onLibraryChanged } from "./api";
import type { DashboardDto } from "./bindings/DashboardDto";

/** The latest dashboard, refreshed by `library-changed` events. */
export function useDashboard(): DashboardDto | null {
  const [dashboard, setDashboard] = useState<DashboardDto | null>(null);
  useEffect(() => {
    let active = true;
    void api.dashboard().then((value) => active && setDashboard(value));
    const unlisten = onLibraryChanged((value) => active && setDashboard(value));
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, []);
  return dashboard;
}

export function isBusy(dashboard: DashboardDto | null): boolean {
  if (dashboard === null) return false;
  const { scans, hashing, previews } = dashboard;
  return [scans, hashing, previews].some((queue) => queue.queued + queue.running > 0);
}
