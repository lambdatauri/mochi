import { useState } from "react";

import { api, errorMessage } from "./api";
import type { AnalysisRequestDto } from "./bindings/AnalysisRequestDto";
import type { AnalysisScopeDto } from "./bindings/AnalysisScopeDto";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { ContextMenuItem } from "./components/ContextMenu";
import { useToast } from "./components/Toast";
import { formatCount, plural } from "./format";
import { activeLanguage, defineMessages, useMessages } from "./i18n";

const messages = defineMessages({
  en: {
    activity: "View activity",
    openDetails: "Open details",
    analyzeImage: "Analyze image",
    descriptions: "descriptions",
    sceneTags: "scene tags",
    animals: "animal names",
    noImages: " (no images)",
    analyzed: (n: number) => `${plural(n, "image")} already analyzed`,
    alreadyQueued: (n: number) => `${plural(n, "image")} already queued`,
    sceneAlready: (n: number) => `${plural(n, "image")} already done or queued for scene tags`,
    nothingNew: (detail: string) => `Nothing new to analyze${detail}.`,
    forAnalysis: (n: number) => `${plural(n, "image")} for analysis`,
    forTask: (n: number, task: string) => `${plural(n, "image")} for ${task}`,
    nextTask: (n: number, task: string) => `${n} for ${task}`,
    twoTasks: (first: string, second: string) => `${first} and ${second}`,
    threeTasks: (first: string, second: string, third: string) => `${first}, ${second}, and ${third}`,
    queued: (head: string, detail: string) => `Queued ${head}${detail}.`,
    analyzeSelected: (n: number) => `Analyze ${plural(n, "selected image")}`,
  },
  es: {
    activity: "Ver actividad",
    openDetails: "Abrir detalles",
    analyzeImage: "Analizar imagen",
    descriptions: "descripciones",
    sceneTags: "etiquetas de escenas",
    animals: "nombres de animales",
    noImages: " (sin imágenes)",
    analyzed: (n: number) => plural(n, "imagen ya analizada", "imágenes ya analizadas"),
    alreadyQueued: (n: number) => plural(n, "imagen ya en cola", "imágenes ya en cola"),
    sceneAlready: (n: number) => `${plural(n, "imagen", "imágenes")} con etiquetas de escenas listas o en cola`,
    nothingNew: (detail: string) => `No hay nada nuevo que analizar${detail}.`,
    forAnalysis: (n: number) => `${plural(n, "imagen", "imágenes")} para analizar`,
    forTask: (n: number, task: string) => `${plural(n, "imagen", "imágenes")} para ${task}`,
    nextTask: (n: number, task: string) => `${formatCount(n)} para ${task}`,
    twoTasks: (first: string, second: string) => `${first} y ${second}`,
    threeTasks: (first: string, second: string, third: string) => `${first}, ${second} y ${third}`,
    queued: (head: string, detail: string) => `En cola: ${head}${detail}.`,
    analyzeSelected: (n: number) => `Analizar ${plural(n, "imagen seleccionada", "imágenes seleccionadas")}`,
  },
});

/** Queue analysis for a scope and report what was queued. */
export function useAnalyze(onOpenActivity: () => void) {
  const t = useMessages(messages);
  const { showToast } = useToast();
  const [pending, setPending] = useState(false);

  const analyze = async (scope: AnalysisScopeDto): Promise<boolean> => {
    setPending(true);
    try {
      const request = await api.analyze(scope);
      const message = analysisMessage(request);
      showToast({ message, action: { label: t.activity, onClick: onOpenActivity } });
      return true;
    } catch (reason) {
      showToast({ message: errorMessage(reason) });
      return false;
    } finally {
      setPending(false);
    }
  };

  return { analyze, pending };
}

/**
 * What Analyze queued: descriptions from the AI model, scene tags from the
 * scene pack, or both, whichever are set up.
 */
export function analysisMessage(request: AnalysisRequestDto): string {
  const t = messages[activeLanguage()];
  const queued = [
    request.queued > 0 ? { count: request.queued, kind: "descriptions" as const } : null,
    request.sceneQueued > 0 ? { count: request.sceneQueued, kind: "sceneTags" as const } : null,
    request.animalQueued > 0 ? { count: request.animalQueued, kind: "animals" as const } : null,
  ].filter((part) => part !== null);
  const skipped = [
    request.alreadyAnalyzed > 0 ? t.analyzed(request.alreadyAnalyzed) : null,
    request.alreadyQueued > 0 ? t.alreadyQueued(request.alreadyQueued) : null,
    request.sceneAlready > 0 ? t.sceneAlready(request.sceneAlready) : null,
  ].filter((part) => part !== null);
  const detail = skipped.length > 0 ? ` (${skipped.join(", ")})` : "";
  const [first, second, third] = queued;
  if (first === undefined) return t.nothingNew(detail || t.noImages);
  const firstTask = t.forTask(first.count, t[first.kind]);
  const head = second === undefined ? (first.kind === "descriptions" ? t.forAnalysis(first.count) : firstTask)
    : third === undefined ? t.twoTasks(firstTask, t.nextTask(second.count, t[second.kind]))
    : t.threeTasks(firstTask, t.nextTask(second.count, t[second.kind]), t.nextTask(third.count, t[third.kind]));
  return t.queued(head, detail);
}

/**
 * A tile's right-click menu. Right-clicking a photo inside a multi-photo
 * selection acts on the whole selection, as file managers do; otherwise it
 * acts on that photo alone.
 */
export function assetMenuItems({ asset, selectedIds, analyzing, onOpen, analyze, onSelectionAnalyzed, openIn }: {
  asset: AssetTileDto;
  selectedIds: ReadonlySet<string>;
  analyzing: boolean;
  onOpen: (id: string) => void;
  analyze: (scope: AnalysisScopeDto) => Promise<boolean>;
  onSelectionAnalyzed: () => void;
  /** Items that hand the images to an external editor. */
  openIn?: (ids: string[]) => ContextMenuItem[];
}): ContextMenuItem[] {
  const t = messages[activeLanguage()];
  const open = { label: t.openDetails, onSelect: () => onOpen(asset.id) };
  if (selectedIds.has(asset.id) && selectedIds.size > 1) {
    const ids = [...selectedIds];
    return [open, {
      label: t.analyzeSelected(ids.length),
      disabled: analyzing,
      onSelect: () => void analyze({ kind: "assets", assetIds: ids })
        .then((queued) => { if (queued) onSelectionAnalyzed(); }),
    }, ...(openIn?.(ids) ?? [])];
  }
  return [open, {
    label: t.analyzeImage,
    disabled: analyzing,
    onSelect: () => void analyze({ kind: "assets", assetIds: [asset.id] }),
  }, ...(openIn?.([asset.id]) ?? [])];
}
