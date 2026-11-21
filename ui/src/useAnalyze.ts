import { useState } from "react";

import { api, errorMessage } from "./api";
import type { AnalysisRequestDto } from "./bindings/AnalysisRequestDto";
import type { AnalysisScopeDto } from "./bindings/AnalysisScopeDto";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { ContextMenuItem } from "./components/ContextMenu";
import { useToast } from "./components/Toast";
import { plural } from "./format";

/** Queue analysis for a scope and report what was queued. */
export function useAnalyze(onOpenActivity: () => void) {
  const { showToast } = useToast();
  const [pending, setPending] = useState(false);

  const analyze = async (scope: AnalysisScopeDto): Promise<boolean> => {
    setPending(true);
    try {
      const request = await api.analyze(scope);
      const message = analysisMessage(request);
      showToast({ message, action: { label: "View activity", onClick: onOpenActivity } });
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
  const queued = [
    request.queued > 0 ? { count: request.queued, what: "descriptions" } : null,
    request.sceneQueued > 0 ? { count: request.sceneQueued, what: "scene tags" } : null,
    request.animalQueued > 0 ? { count: request.animalQueued, what: "animal names" } : null,
  ].filter((part) => part !== null);
  const skipped = [
    request.alreadyAnalyzed > 0 ? `${plural(request.alreadyAnalyzed, "image")} already analyzed` : null,
    request.alreadyQueued > 0 ? `${plural(request.alreadyQueued, "image")} already queued` : null,
    request.sceneAlready > 0 ? `${plural(request.sceneAlready, "image")} already done or queued for scene tags` : null,
  ].filter((part) => part !== null);
  const detail = skipped.length > 0 ? ` (${skipped.join(", ")})` : "";
  const [first, second, third] = queued;
  if (first === undefined) return `Nothing new to analyze${detail || " (no images)"}.`;
  const head = second === undefined && first.what === "descriptions"
    ? `${plural(first.count, "image")} for analysis`
    : second === undefined
      ? `${plural(first.count, "image")} for ${first.what}`
      : third === undefined
        ? `${plural(first.count, "image")} for ${first.what} and ${second.count} for ${second.what}`
        : `${plural(first.count, "image")} for ${first.what}, ${second.count} for ${second.what}, and ${third.count} for ${third.what}`;
  return `Queued ${head}${detail}.`;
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
  const open = { label: "Open details", onSelect: () => onOpen(asset.id) };
  if (selectedIds.has(asset.id) && selectedIds.size > 1) {
    const ids = [...selectedIds];
    return [open, {
      label: `Analyze ${plural(ids.length, "selected image")}`,
      disabled: analyzing,
      onSelect: () => void analyze({ kind: "assets", assetIds: ids })
        .then((queued) => { if (queued) onSelectionAnalyzed(); }),
    }, ...(openIn?.(ids) ?? [])];
  }
  return [open, {
    label: "Analyze image",
    disabled: analyzing,
    onSelect: () => void analyze({ kind: "assets", assetIds: [asset.id] }),
  }, ...(openIn?.([asset.id]) ?? [])];
}
