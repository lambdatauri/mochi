import { useState } from "react";

import { api, errorMessage } from "./api";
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
      const skipped = request.alreadyAnalyzed + request.alreadyQueued;
      const message = request.queued > 0
        ? `Queued ${plural(request.queued, "image")} for analysis${skipped > 0 ? ` (${formatSkipped(request.alreadyAnalyzed, request.alreadyQueued)})` : ""}.`
        : `Nothing new to analyze (${formatSkipped(request.alreadyAnalyzed, request.alreadyQueued)}).`;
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

function formatSkipped(analyzed: number, queued: number): string {
  const parts = [
    analyzed > 0 ? `${plural(analyzed, "image")} already analyzed` : null,
    queued > 0 ? `${plural(queued, "image")} already queued` : null,
  ].filter((part) => part !== null);
  return parts.length > 0 ? parts.join(", ") : "no images";
}

/**
 * A tile's right-click menu. Right-clicking a photo inside a multi-photo
 * selection acts on the whole selection, as file managers do; otherwise it
 * acts on that photo alone.
 */
export function assetMenuItems({ asset, selectedIds, analyzing, onOpen, analyze, onSelectionAnalyzed }: {
  asset: AssetTileDto;
  selectedIds: ReadonlySet<string>;
  analyzing: boolean;
  onOpen: (id: string) => void;
  analyze: (scope: AnalysisScopeDto) => Promise<boolean>;
  onSelectionAnalyzed: () => void;
}): ContextMenuItem[] {
  const open = { label: "Open details", onSelect: () => onOpen(asset.id) };
  if (selectedIds.has(asset.id) && selectedIds.size > 1) {
    const ids = [...selectedIds];
    return [open, {
      label: `Analyze ${plural(ids.length, "selected image")}`,
      disabled: analyzing,
      onSelect: () => void analyze({ kind: "assets", assetIds: ids })
        .then((queued) => { if (queued) onSelectionAnalyzed(); }),
    }];
  }
  return [open, {
    label: "Analyze image",
    disabled: analyzing,
    onSelect: () => void analyze({ kind: "assets", assetIds: [asset.id] }),
  }];
}
