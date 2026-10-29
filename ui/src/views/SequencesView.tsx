import { useCallback, useEffect, useRef, useState } from "react";

import { api, errorMessage, imageUrl, PAGE_SIZE } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import type { SequenceDetailDto } from "../bindings/SequenceDetailDto";
import type { SequenceSummaryDto } from "../bindings/SequenceSummaryDto";
import { AssetGrid } from "../components/AssetGrid";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatCaptureTime, formatDuration, formatShutter, plural } from "../format";
import { AssetPanel } from "./AssetPanel";

/** "every 13 s · 50 min", the cadence and length of a sequence. */
export function sequenceTiming(sequence: SequenceSummaryDto): string {
  const interval = `every ${formatDuration(sequence.intervalSeconds)}`;
  return `${interval} · ${formatDuration(sequence.endedAt - sequence.startedAt)}`;
}

function exposure(sequence: SequenceSummaryDto): string | null {
  const shortest = formatShutter(sequence.shortestShutterSeconds);
  const longest = formatShutter(sequence.longestShutterSeconds);
  if (!shortest || !longest) return null;
  return shortest === longest ? shortest : `${shortest}–${longest}`;
}

function title(sequence: SequenceSummaryDto): string {
  return formatCaptureTime(sequence.startedAt) ?? "Sequence";
}

export function SequencesView({ sequenceId, onOpenSequence, onOpenGroup }: {
  sequenceId: string | null; onOpenSequence: (id: string | null) => void;
  onOpenGroup: (id: string) => void;
}) {
  const { showToast } = useToast();
  const [sequences, setSequences] = useState<SequenceSummaryDto[]>([]);
  const [sequence, setSequence] = useState<SequenceDetailDto | null>(null);
  const [assets, setAssets] = useState<AssetTileDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const paging = useRef(false);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    let current = true;
    queueMicrotask(() => {
      if (current) { setLoading(true); setError(null); setAssets([]); setActiveId(null); }
    });
    const load = sequenceId
      ? api.sequence(sequenceId).then(async (detail) => {
        const first = detail ? await api.assetsById(detail.assetIds.slice(0, PAGE_SIZE)) : [];
        if (current) { setSequence(detail); setAssets(first); }
      })
      : api.sequences().then((list) => { if (current) setSequences(list); });
    void load.catch((reason: unknown) => { if (current) setError(errorMessage(reason)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [sequenceId]);

  const loadMore = useCallback(() => {
    if (!sequence || paging.current || assets.length >= sequence.assetIds.length) return;
    paging.current = true;
    void api.assetsById(sequence.assetIds.slice(assets.length, assets.length + PAGE_SIZE))
      .then((page) => setAssets((current) => [...current, ...page]))
      .catch((reason: unknown) => setError(errorMessage(reason)))
      .finally(() => { paging.current = false; });
  }, [sequence, assets.length]);

  const createGroup = async () => {
    if (!sequence) return;
    const trimmed = name.trim();
    if (!trimmed || trimmed.length > 120) { setNameError("Name must be 1–120 characters."); return; }
    setPending(true); setNameError(null);
    try {
      const id = await api.createGroup(trimmed, sequence.assetIds, []);
      setNaming(false);
      showToast({ message: "Group created", action: { label: "Open group", onClick: () => onOpenGroup(id) } });
    } catch (reason) { setNameError(errorMessage(reason)); }
    finally { setPending(false); }
  };

  if (!sequenceId) return <section className="page groups-page"><h1>Sequences</h1>
    <p className="muted">Runs of 20 or more photos taken at a steady interval by one camera and lens,
      such as timelapses. They are found from capture times and update as folders are indexed.</p>
    {error && <p role="alert" className="notice">{error}</p>}
    {loading ? <p className="muted">Finding sequences…</p> : sequences.length === 0 ?
      <div className="empty"><h2>No sequences found</h2>
        <p>Sequences appear once photos shot at a steady interval have been indexed and previewed.</p></div> :
      <div className="group-cards">{sequences.map((item) => <button className="group-card" type="button"
        key={item.id} onClick={() => onOpenSequence(item.id)}>
        <div className="group-cover"><img src={imageUrl("thumb", item.coverAssetId)} alt="" /></div>
        <strong>{title(item)}</strong>
        <span>{plural(item.frameCount, "photo")} · {sequenceTiming(item)}</span>
        <span className="muted">{[item.camera, exposure(item)].filter(Boolean).join(" · ")}</span>
      </button>)}</div>}
  </section>;

  const summary = sequence?.summary;
  return <div className="library group-detail">
    <div className="library-main">
      <button className="back-button" type="button" onClick={() => onOpenSequence(null)}>← Sequences</button>
      {error && <p role="alert" className="notice">{error}</p>}
      {loading ? <p className="muted">Loading sequence…</p> : !sequence || !summary ?
        <p>This sequence is no longer detected.</p> : <>
        <header className="group-header"><div>
          <h1>{title(summary)}</h1>
          <span className="muted">{plural(summary.frameCount, "photo")} · {sequenceTiming(summary)}
            {" · ends "}{formatCaptureTime(summary.endedAt)}</span>
          <p className="muted">{[summary.camera, summary.lens, exposure(summary)].filter(Boolean).join(" · ")}</p>
        </div>
          <div className="group-actions">
            <button type="button" className="primary" onClick={() => {
              setName(`Sequence ${title(summary)}`); setNameError(null); setNaming(true);
            }}>Create group</button>
          </div>
        </header>
        <h2>Photos</h2><AssetGrid assets={assets} total={sequence.assetIds.length}
          hasMore={assets.length < sequence.assetIds.length} loadMore={loadMore}
          activeId={activeId} onOpen={setActiveId}
          empty={<p className="muted">No photos in this sequence.</p>} />
      </>}
    </div>
    {activeId && <AssetPanel assetId={activeId} version={sequence} onClose={() => setActiveId(null)}
      navigation={sequence ? { ids: assets.map((asset) => asset.id), total: sequence.assetIds.length,
        hasMore: assets.length < sequence.assetIds.length, loadMore, onOpen: setActiveId } : undefined} />}
    {naming && <Dialog title="Create group from sequence" onClose={() => { if (!pending) setNaming(false); }}>
      <label>Group name<input value={name} maxLength={120} disabled={pending} autoFocus
        onChange={(event) => setName(event.target.value)}
        onKeyDown={(event) => { if (event.key === "Enter") void createGroup(); }} /></label>
      {nameError && <p role="alert" className="form-error">{nameError}</p>}
      <div className="dialog-actions"><button type="button" onClick={() => setNaming(false)} disabled={pending}>Cancel</button>
        <button type="button" className="primary" disabled={pending} onClick={() => void createGroup()}>Create group</button></div>
    </Dialog>}
  </div>;
}
