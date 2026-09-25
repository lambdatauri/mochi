import type { DashboardDto } from "../bindings/DashboardDto";
import type { QueueDto } from "../bindings/QueueDto";
import { formatCount } from "../format";

function Stat({ label, value, hint }: { label: string; value: number; hint?: string }) {
  return (
    <div className="stat">
      <div className="stat-value">{formatCount(value)}</div>
      <div className="stat-label">{label}</div>
      {hint !== undefined && <div className="stat-hint">{hint}</div>}
    </div>
  );
}

function Queue({ label, queue }: { label: string; queue: QueueDto }) {
  const pending = queue.queued + queue.running;
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>{pending === 0 ? "Idle" : `${formatCount(pending)} to do`}</td>
      <td>{queue.running > 0 ? `${queue.running} running` : ""}</td>
      <td className={queue.failed > 0 ? "warn" : ""}>
        {queue.failed > 0 ? `${formatCount(queue.failed)} failed` : ""}
      </td>
    </tr>
  );
}

export function ActivityView({ dashboard }: { dashboard: DashboardDto | null }) {
  if (dashboard === null) return <p className="muted">Loading…</p>;
  return (
    <section className="page">
      <h1>Activity</h1>
      <div className="stats">
        <Stat label="Unique images" value={dashboard.uniqueImages} />
        <Stat
          label="File copies"
          value={dashboard.fileCopies}
          hint={`${formatCount(dashboard.duplicateCopies)} duplicates`}
        />
        <Stat label="Previews ready" value={dashboard.previewsReady} />
        <Stat label="Preview failures" value={dashboard.previewsFailed} />
        <Stat label="Offline images" value={dashboard.offlineImages} />
      </div>
      <h2>Work queue</h2>
      <table className="queues">
        <tbody>
          <Queue label="Folder scans" queue={dashboard.scans} />
          <Queue label="Hashing" queue={dashboard.hashing} />
          <Queue label="Previews" queue={dashboard.previews} />
        </tbody>
      </table>
      <p className="muted">
        AI descriptions and tags are not connected yet. Loupe never modifies your original files.
      </p>
    </section>
  );
}
