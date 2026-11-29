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
import { activeLanguage, defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    title: "Sequences",
    sequence: "Sequence",
    back: "← Sequences",
    nameError: "Name must be 1–120 characters.",
    created: "Group created",
    openGroup: "Open group",
    loading: "Finding sequences…",
    emptyTitle: "No sequences found",
    emptyHint: "Sequences appear once photos shot at a steady interval have been indexed and previewed.",
    loadingSequence: "Loading sequence…",
    notFound: "This sequence is no longer detected.",
    create: "Create group",
    photos: "Photos",
    noPhotos: "No photos in this sequence.",
    createFromSequence: "Create group from sequence",
    groupName: "Group name",
    cancel: "Cancel",
    timing: (interval: string, duration: string) => `every ${interval} · ${duration}`,
    photoCount: (n: number) => plural(n, "photo"),
    ends: (time: string | null) => ` · ends ${time ?? ""}`,
    defaultGroupName: (title: string) => `Sequence ${title}`,
    intro: "Runs of 20 or more photos taken at a steady interval by one camera and lens, " +
      "such as timelapses. They are found from capture times and update as folders are indexed.",
  },
  es: {
    title: "Secuencias",
    sequence: "Secuencia",
    back: "← Secuencias",
    nameError: "El nombre debe tener entre 1 y 120 caracteres.",
    created: "Grupo creado",
    openGroup: "Abrir grupo",
    loading: "Buscando secuencias…",
    emptyTitle: "No se encontraron secuencias",
    emptyHint: "Las secuencias aparecen después de indexar y generar vistas previas de las fotos " +
      "tomadas a intervalos regulares.",
    loadingSequence: "Cargando secuencia…",
    notFound: "Ya no se detecta esta secuencia.",
    create: "Crear grupo",
    photos: "Fotos",
    noPhotos: "No hay fotos en esta secuencia.",
    createFromSequence: "Crear grupo a partir de la secuencia",
    groupName: "Nombre del grupo",
    cancel: "Cancelar",
    timing: (interval: string, duration: string) => `cada ${interval} · ${duration}`,
    photoCount: (n: number) => plural(n, "foto"),
    ends: (time: string | null) => ` · termina a las ${time ?? ""}`,
    defaultGroupName: (title: string) => `Secuencia ${title}`,
    intro: "Series de 20 fotos o más tomadas a intervalos regulares con la misma cámara y el mismo lente, " +
      "como los timelapses. Se detectan por la hora de captura y se actualizan al indexar las carpetas.",
  },
});

/** "every 13 s · 50 min", the cadence and length of a sequence. */
export function sequenceTiming(sequence: SequenceSummaryDto): string {
  return messages[activeLanguage()].timing(
    formatDuration(sequence.intervalSeconds), formatDuration(sequence.endedAt - sequence.startedAt),
  );
}

function exposure(sequence: SequenceSummaryDto): string | null {
  const shortest = formatShutter(sequence.shortestShutterSeconds);
  const longest = formatShutter(sequence.longestShutterSeconds);
  if (!shortest || !longest) return null;
  return shortest === longest ? shortest : `${shortest}–${longest}`;
}

function title(sequence: SequenceSummaryDto): string {
  return formatCaptureTime(sequence.startedAt) ?? messages[activeLanguage()].sequence;
}

export function SequencesView({ sequenceId, onOpenSequence, onOpenGroup }: {
  sequenceId: string | null; onOpenSequence: (id: string | null) => void;
  onOpenGroup: (id: string) => void;
}) {
  const t = useMessages(messages);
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
    if (!trimmed || trimmed.length > 120) { setNameError(t.nameError); return; }
    setPending(true); setNameError(null);
    try {
      const id = await api.createGroup(trimmed, sequence.assetIds, []);
      setNaming(false);
      showToast({ message: t.created, action: { label: t.openGroup, onClick: () => onOpenGroup(id) } });
    } catch (reason) { setNameError(errorMessage(reason)); }
    finally { setPending(false); }
  };

  if (!sequenceId) return <section className="page groups-page"><h1>{t.title}</h1>
    <p className="muted">{t.intro}</p>
    {error && <p role="alert" className="notice">{error}</p>}
    {loading ? <p className="muted">{t.loading}</p> : sequences.length === 0 ?
      <div className="empty"><h2>{t.emptyTitle}</h2>
        <p>{t.emptyHint}</p></div> :
      <div className="group-cards">{sequences.map((item) => <button className="group-card" type="button"
        key={item.id} onClick={() => onOpenSequence(item.id)}>
        <div className="group-cover"><img src={imageUrl("thumb", item.coverAssetId)} alt="" /></div>
        <strong>{title(item)}</strong>
        <span>{t.photoCount(item.frameCount)} · {sequenceTiming(item)}</span>
        <span className="muted">{[item.camera, exposure(item)].filter(Boolean).join(" · ")}</span>
      </button>)}</div>}
  </section>;

  const summary = sequence?.summary;
  return <div className="library group-detail">
    <div className="library-main">
      <button className="back-button" type="button" onClick={() => onOpenSequence(null)}>{t.back}</button>
      {error && <p role="alert" className="notice">{error}</p>}
      {loading ? <p className="muted">{t.loadingSequence}</p> : !sequence || !summary ?
        <p>{t.notFound}</p> : <>
        <header className="group-header"><div>
          <h1>{title(summary)}</h1>
          <span className="muted">{t.photoCount(summary.frameCount)} · {sequenceTiming(summary)}
            {t.ends(formatCaptureTime(summary.endedAt))}</span>
          <p className="muted">{[summary.camera, summary.lens, exposure(summary)].filter(Boolean).join(" · ")}</p>
        </div>
          <div className="group-actions">
            <button type="button" className="primary" onClick={() => {
              setName(t.defaultGroupName(title(summary))); setNameError(null); setNaming(true);
            }}>{t.create}</button>
          </div>
        </header>
        <h2>{t.photos}</h2><AssetGrid assets={assets} total={sequence.assetIds.length}
          hasMore={assets.length < sequence.assetIds.length} loadMore={loadMore}
          activeId={activeId} onOpen={setActiveId}
          empty={<p className="muted">{t.noPhotos}</p>} />
      </>}
    </div>
    {activeId && <AssetPanel assetId={activeId} version={sequence} onClose={() => setActiveId(null)}
      navigation={sequence ? { ids: assets.map((asset) => asset.id), total: sequence.assetIds.length,
        hasMore: assets.length < sequence.assetIds.length, loadMore, onOpen: setActiveId } : undefined} />}
    {naming && <Dialog title={t.createFromSequence} onClose={() => { if (!pending) setNaming(false); }}>
      <label>{t.groupName}<input value={name} maxLength={120} disabled={pending} autoFocus
        onChange={(event) => setName(event.target.value)}
        onKeyDown={(event) => { if (event.key === "Enter") void createGroup(); }} /></label>
      {nameError && <p role="alert" className="form-error">{nameError}</p>}
      <div className="dialog-actions"><button type="button" onClick={() => setNaming(false)} disabled={pending}>{t.cancel}</button>
        <button type="button" className="primary" disabled={pending} onClick={() => void createGroup()}>{t.create}</button></div>
    </Dialog>}
  </div>;
}
