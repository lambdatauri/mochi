import { useCallback, useEffect, useRef, useState } from "react";

import { api, errorMessage, imageUrl, onLightcraftProgress } from "../api";
import type { AssetTileDto } from "../bindings/AssetTileDto";
import type { CursorDto } from "../bindings/CursorDto";
import type { GroupCursorDto } from "../bindings/GroupCursorDto";
import type { GroupDetailDto } from "../bindings/GroupDetailDto";
import type { GroupSummaryDto } from "../bindings/GroupSummaryDto";
import type { LightroomPluginStatusDto } from "../bindings/LightroomPluginStatusDto";
import { AssetGrid } from "../components/AssetGrid";
import { Dialog } from "../components/Dialog";
import { TagInput } from "../components/TagInput";
import { useToast } from "../components/Toast";
import { assetMenuItems, useAnalyze } from "../useAnalyze";
import { useOpenInEditor } from "../useOpenInEditor";
import { formatCount, plural } from "../format";
import { AssetPanel } from "./AssetPanel";
import { openedInLightcraftMessage } from "./lightcraft";
import { openedInLightroomMessage } from "./LightroomSection";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    title: "Groups",
    back: "← Groups",
    nameError: "Name must be 1–120 characters.",
    removed: "Removed from group",
    deleted: "Group deleted",
    loading: "Loading groups…",
    emptyTitle: "No groups yet",
    emptyHint: "Select images in Library and choose Create group.",
    noCover: "No cover",
    loadMore: "Load more groups",
    loadingGroup: "Loading group…",
    notFound: "Group not found.",
    groupName: "Group name",
    save: "Save",
    cancel: "Cancel",
    rename: "Rename",
    analyze: "Analyze group",
    showInLibrary: "Show in Library",
    lightroomHint: "Add these images to Lightroom Classic where they are, as a collection",
    openLightroom: "Open in Lightroom Classic",
    lightcraftHint: "Add these images to LightCraft where they are, as an album",
    openLightcraft: "Open in LightCraft",
    sending: "Sending to LightCraft…",
    stopHint: "Stop after LightCraft finishes the photos it is adding now; what was added stays",
    stopping: "Stopping…",
    stopSending: "Stop sending",
    deleteGroup: "Delete group",
    manualTags: "Manual tags",
    addTag: "Add group tag",
    inheritedTags: "Inherited from images",
    noInheritedTags: "No inherited tags",
    removeFromGroup: "Remove from group",
    clear: "Clear",
    images: "Images",
    noImages: "No images in this group.",
    confirmDelete: "Delete group?",
    deleteHint: "This removes the group. Images stay in Library.",
    imageCount: (n: number) => plural(n, "image"),
    sendingProgress: (done: string, total: string) => `Sending to LightCraft… ${done} of ${total}`,
    inheritedCount: (count: string, total: number) => `From ${count} of ${plural(total, "image")}`,
    selected: (n: number) => `${formatCount(n)} selected`,
  },
  es: {
    title: "Grupos",
    back: "← Grupos",
    nameError: "El nombre debe tener entre 1 y 120 caracteres.",
    removed: "Se quitaron las imágenes del grupo",
    deleted: "Grupo eliminado",
    loading: "Cargando grupos…",
    emptyTitle: "Aún no hay grupos",
    emptyHint: "Selecciona imágenes en la biblioteca y elige Crear grupo.",
    noCover: "Sin portada",
    loadMore: "Cargar más grupos",
    loadingGroup: "Cargando grupo…",
    notFound: "No se encontró el grupo.",
    groupName: "Nombre del grupo",
    save: "Guardar",
    cancel: "Cancelar",
    rename: "Renombrar",
    analyze: "Analizar grupo",
    showInLibrary: "Mostrar en la biblioteca",
    lightroomHint: "Agrega estas imágenes a Lightroom Classic como una colección, en su ubicación original",
    openLightroom: "Abrir en Lightroom Classic",
    lightcraftHint: "Agrega estas imágenes a LightCraft como un álbum, en su ubicación original",
    openLightcraft: "Abrir en LightCraft",
    sending: "Enviando a LightCraft…",
    stopHint: "Detén el envío cuando LightCraft termine de agregar las fotos en curso. " +
      "Las fotos agregadas se conservan",
    stopping: "Deteniendo…",
    stopSending: "Detener envío",
    deleteGroup: "Eliminar grupo",
    manualTags: "Etiquetas manuales",
    addTag: "Agregar etiqueta al grupo",
    inheritedTags: "Heredadas de las imágenes",
    noInheritedTags: "Sin etiquetas heredadas",
    removeFromGroup: "Quitar del grupo",
    clear: "Limpiar",
    images: "Imágenes",
    noImages: "No hay imágenes en este grupo.",
    confirmDelete: "¿Eliminar el grupo?",
    deleteHint: "Se eliminará el grupo. Las imágenes seguirán en la biblioteca.",
    imageCount: (n: number) => plural(n, "imagen", "imágenes"),
    sendingProgress: (done: string, total: string) => `Enviando a LightCraft… ${done} de ${total}`,
    inheritedCount: (count: string, total: number) => `De ${count} de ${plural(total, "imagen", "imágenes")}`,
    selected: (n: number) => plural(n, "imagen seleccionada", "imágenes seleccionadas"),
  },
});

export function GroupsView({ groupId, onOpenGroup, onShowInLibrary, onOpenActivity }: {
  groupId: string | null; onOpenGroup: (id: string | null) => void;
  onShowInLibrary: (id: string, name: string) => void; onOpenActivity: () => void;
}) {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const { analyze, pending: analyzing } = useAnalyze(onOpenActivity);
  const openIn = useOpenInEditor();
  const [groups, setGroups] = useState<GroupSummaryDto[]>([]);
  const [nextGroup, setNextGroup] = useState<GroupCursorDto | null>(null);
  const [group, setGroup] = useState<GroupDetailDto | null>(null);
  const [assets, setAssets] = useState<AssetTileDto[]>([]);
  const [nextAsset, setNextAsset] = useState<CursorDto | null>(null);
  const [assetTotal, setAssetTotal] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const anchor = useRef<string | null>(null);
  const paging = useRef(false);
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [tagError, setTagError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [lightroom, setLightroom] = useState<LightroomPluginStatusDto | null>(null);
  const [lightcraft, setLightcraft] = useState(false);
  const [sending, setSending] = useState(false);
  const [sendingToLightcraft, setSendingToLightcraft] = useState(false);
  const [lightcraftProgress, setLightcraftProgress] = useState<{ done: number; total: number } | null>(null);
  const [stoppingLightcraft, setStoppingLightcraft] = useState(false);

  useEffect(() => {
    let current = true;
    api.lightroomPlugin().then((plugin) => { if (current) setLightroom(plugin.status); },
      () => { if (current) setLightroom(null); });
    api.lightcraft().then((found) => { if (current) setLightcraft(found.installed); },
      () => { if (current) setLightcraft(false); });
    return () => { current = false; };
  }, []);

  const refreshGroup = useCallback(async (id: string) => {
    const detail = await api.group(id);
    setGroup(detail); setName(detail?.name ?? "");
  }, []);

  useEffect(() => {
    let current = true;
    queueMicrotask(() => {
      if (current) { setLoading(true); setError(null); setSelectedIds(new Set()); setAssets([]); }
    });
    if (groupId) {
      void Promise.all([api.group(groupId), api.groupAssets(groupId, null)]).then(([detail, page]) => {
        if (!current) return;
        setGroup(detail); setName(detail?.name ?? ""); setAssets(page.assets); setNextAsset(page.next);
        setAssetTotal(page.total ?? null);
      }).catch((reason: unknown) => { if (current) setError(errorMessage(reason)); })
        .finally(() => { if (current) setLoading(false); });
    } else {
      void api.groups(null).then((page) => {
        if (current) { setGroups(page.groups); setNextGroup(page.next); }
      }).catch((reason: unknown) => { if (current) setError(errorMessage(reason)); })
        .finally(() => { if (current) setLoading(false); });
    }
    return () => { current = false; };
  }, [groupId]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setSelectedIds(new Set());
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  const loadGroups = async () => {
    if (!nextGroup) return;
    try { const page = await api.groups(nextGroup); setGroups((current) => [...current, ...page.groups]); setNextGroup(page.next); }
    catch (reason) { setError(errorMessage(reason)); }
  };
  const loadAssets = useCallback(() => {
    if (!groupId || !nextAsset || paging.current) return;
    paging.current = true;
    void api.groupAssets(groupId, nextAsset).then((page) => {
      setAssets((current) => [...current, ...page.assets]); setNextAsset(page.next);
    }).catch((reason: unknown) => setError(errorMessage(reason)))
      .finally(() => { paging.current = false; });
  }, [groupId, nextAsset]);
  const toggle = (id: string, modifiers: { shiftKey: boolean }) => {
    setSelectedIds((current) => {
      const next = new Set(current);
      const start = assets.findIndex((asset) => asset.id === anchor.current);
      const end = assets.findIndex((asset) => asset.id === id);
      if (modifiers.shiftKey && start >= 0 && end >= 0) {
        for (let index = Math.min(start, end); index <= Math.max(start, end); index++) {
          const asset = assets[index]; if (asset) next.add(asset.id);
        }
      } else if (next.has(id)) next.delete(id); else next.add(id);
      return next;
    });
    anchor.current = id;
  };
  const rename = async () => {
    if (!groupId) return;
    const trimmed = name.trim();
    if (!trimmed || trimmed.length > 120) { setNameError(t.nameError); return; }
    setPending(true); setNameError(null);
    try { await api.renameGroup(groupId, trimmed); await refreshGroup(groupId); setEditing(false); }
    catch (reason) { setNameError(errorMessage(reason)); }
    finally { setPending(false); }
  };
  const saveTags = async (tags: string[]) => {
    if (!groupId) return;
    setTagError(null);
    try { await api.setGroupTags(groupId, tags); await refreshGroup(groupId); }
    catch (reason) { setTagError(errorMessage(reason)); }
  };
  const remove = async () => {
    if (!groupId) return;
    setPending(true); setError(null);
    try {
      await api.removeFromGroup(groupId, [...selectedIds]);
      const page = await api.groupAssets(groupId, null);
      setAssets(page.assets); setNextAsset(page.next); setAssetTotal(page.total ?? null); setSelectedIds(new Set());
      await refreshGroup(groupId);
      showToast({ message: t.removed });
    } catch (reason) { setError(errorMessage(reason)); }
    finally { setPending(false); }
  };
  const openInLightroom = async () => {
    if (!groupId) return;
    setSending(true); setError(null);
    try { showToast({ message: openedInLightroomMessage(await api.openGroupInLightroom(groupId)) }); }
    catch (reason) { setError(errorMessage(reason)); }
    finally { setSending(false); }
  };
  const openInLightcraft = async () => {
    if (!groupId) return;
    setSending(true); setSendingToLightcraft(true); setLightcraftProgress(null); setStoppingLightcraft(false);
    setError(null);
    const unlisten = await onLightcraftProgress((progress) => {
      if (progress.groupId === groupId) setLightcraftProgress({ done: progress.done, total: progress.total });
    }).catch(() => null);
    try { showToast({ message: openedInLightcraftMessage(await api.openGroupInLightcraft(groupId)) }); }
    catch (reason) { setError(errorMessage(reason)); }
    finally {
      unlisten?.();
      setSending(false); setSendingToLightcraft(false); setLightcraftProgress(null); setStoppingLightcraft(false);
    }
  };
  const stopLightcraft = async () => {
    setStoppingLightcraft(true);
    try { await api.cancelLightcraftHandoff(); }
    catch (reason) { setError(errorMessage(reason)); setStoppingLightcraft(false); }
  };
  const deleteGroup = async () => {
    if (!groupId) return;
    setPending(true); setError(null);
    try { await api.deleteGroup(groupId); setConfirmDelete(false); onOpenGroup(null); showToast({ message: t.deleted }); }
    catch (reason) { setError(errorMessage(reason)); }
    finally { setPending(false); }
  };

  if (!groupId) return <section className="page groups-page"><h1>{t.title}</h1>
    {error && <p role="alert" className="notice">{error}</p>}
    {loading ? <p className="muted">{t.loading}</p> : groups.length === 0 ?
      <div className="empty"><h2>{t.emptyTitle}</h2><p>{t.emptyHint}</p></div> :
      <div className="group-cards">{groups.map((item) => <button className="group-card" type="button"
        key={item.id} onClick={() => onOpenGroup(item.id)}>
        <div className="group-cover">{item.coverAssetId ?
          <img src={imageUrl("thumb", item.coverAssetId)} alt="" /> : <span>{t.noCover}</span>}</div>
        <strong>{item.name}</strong><span className="muted">{t.imageCount(item.memberCount)}</span>
        <div className="group-tags">{item.manualTags.slice(0, 4).map((tag) =>
          <span className="tag-chip" key={tag}>{tag}</span>)}</div>
      </button>)}</div>}
    {nextGroup && <button type="button" onClick={() => void loadGroups()}>{t.loadMore}</button>}
  </section>;

  return <div className="library group-detail">
    <div className="library-main">
      <button className="back-button" type="button" onClick={() => onOpenGroup(null)}>{t.back}</button>
      {error && <p role="alert" className="notice">{error}</p>}
      {loading ? <p className="muted">{t.loadingGroup}</p> : !group ? <p>{t.notFound}</p> : <>
        <header className="group-header"><div>{editing ? <div className="rename-field">
          <input aria-label={t.groupName} value={name} maxLength={120} disabled={pending}
            onChange={(event) => setName(event.target.value)} onKeyDown={(event) => {
              if (event.key === "Enter") void rename();
              if (event.key === "Escape") { setEditing(false); setName(group.name); setNameError(null); }
            }} />
          <button type="button" onClick={() => void rename()} disabled={pending}>{t.save}</button>
          <button type="button" onClick={() => { setEditing(false); setName(group.name); setNameError(null); }}>{t.cancel}</button>
          {nameError && <p role="alert" className="form-error">{nameError}</p>}
        </div> : <div className="rename-field"><h1>{group.name}</h1>
          <button type="button" onClick={() => setEditing(true)}>{t.rename}</button></div>}
          <span className="muted">{t.imageCount(group.memberCount)}</span></div>
          <div className="group-actions">
            <button type="button" className="primary" disabled={analyzing || group.memberCount === 0}
              onClick={() => void analyze({ kind: "group", groupId: group.id })}>{t.analyze}</button>
            <button type="button" onClick={() => onShowInLibrary(group.id, group.name)}>{t.showInLibrary}</button>
            {lightroom !== null && lightroom !== "unsupported" && <button type="button"
              disabled={sending || group.memberCount === 0} onClick={() => void openInLightroom()}
              title={t.lightroomHint}>
              {t.openLightroom}</button>}
            {lightcraft && <button type="button"
              disabled={sending || group.memberCount === 0} onClick={() => void openInLightcraft()}
              title={t.lightcraftHint}>
              {!sendingToLightcraft ? t.openLightcraft : lightcraftProgress && lightcraftProgress.total > 0
                ? t.sendingProgress(formatCount(lightcraftProgress.done), formatCount(lightcraftProgress.total))
                : t.sending}</button>}
            {sendingToLightcraft && <button type="button" disabled={stoppingLightcraft}
              onClick={() => void stopLightcraft()}
              title={t.stopHint}>
              {stoppingLightcraft ? t.stopping : t.stopSending}</button>}
            <button type="button" onClick={() => setConfirmDelete(true)}>{t.deleteGroup}</button></div>
        </header>
        <section className="group-tag-section"><h2>{t.manualTags}</h2>
          <TagInput value={group.manualTags} onChange={(tags) => void saveTags(tags)}
            suggest={api.keywords} maxCount={50} label={t.addTag} />
          {tagError && <p role="alert" className="form-error">{tagError}</p>}
          <h2>{t.inheritedTags}</h2><div className="group-tags">
            {group.inheritedTags.map((tag) => <span className="inherited-tag" key={tag.keyword}
              title={t.inheritedCount(formatCount(tag.memberCount), group.memberCount)}>
              {tag.keyword} · {formatCount(tag.memberCount)}</span>)}
            {group.inheritedTags.length === 0 && <span className="muted">{t.noInheritedTags}</span>}
          </div>
        </section>
        {selectedIds.size > 0 && <div className="selection-bar"><strong>{t.selected(selectedIds.size)}</strong>
          <button type="button" disabled={pending} onClick={() => void remove()}>{t.removeFromGroup}</button>
          <button type="button" onClick={() => setSelectedIds(new Set())}>{t.clear}</button></div>}
        <h2>{t.images}</h2><AssetGrid assets={assets} total={assetTotal} hasMore={nextAsset !== null} loadMore={loadAssets}
          activeId={activeId} onOpen={setActiveId} selectedIds={selectedIds} onToggleSelect={toggle}
          contextMenu={(asset) => assetMenuItems({
            asset, selectedIds, analyzing, onOpen: setActiveId, analyze,
            onSelectionAnalyzed: () => setSelectedIds(new Set()),
            openIn,
          })}
          empty={<p className="muted">{t.noImages}</p>} />
      </>}
    </div>
    {activeId && <AssetPanel assetId={activeId} version={group} onClose={() => setActiveId(null)}
      navigation={{ ids: assets.map((asset) => asset.id), total: assetTotal, hasMore: nextAsset !== null,
        loadMore: () => void loadAssets(), onOpen: setActiveId }} />}
    {confirmDelete && <Dialog title={t.confirmDelete} onClose={() => { if (!pending) setConfirmDelete(false); }}>
      <p>{t.deleteHint}</p>
      <div className="dialog-actions"><button type="button" onClick={() => setConfirmDelete(false)} disabled={pending}>{t.cancel}</button>
        <button type="button" className="primary" disabled={pending} onClick={() => void deleteGroup()}>{t.deleteGroup}</button></div>
    </Dialog>}
  </div>;
}
