import { useEffect } from "react";

import { api } from "./api";
import type { LibraryImportedDto } from "./bindings/LibraryImportedDto";
import { useToast } from "./components/Toast";
import { plural } from "./format";

/** What a library import applied at this start did, and what to do next. */
export function libraryImportedMessage(imported: LibraryImportedDto): string {
  if (imported.failed)
    return "The library could not be imported. Your previous library is still in use.";
  const next = imported.otherSystem
    ? `Use Locate folder… in Folders for each of its ${plural(imported.folders, "folder")}; unchanged files are not read again.`
    : "Use Quick rescan in Folders to find changes without reading unchanged files again.";
  const previews = imported.missingPreviews > 0
    ? ` Previews for ${plural(imported.missingPreviews, "image")} are made again as folders are scanned.`
    : "";
  const unnamed = imported.unconvertiblePaths > 0
    ? ` ${plural(imported.unconvertiblePaths, "file")} cannot be named on this system and will show as missing.`
    : "";
  return `Library imported. ${next}${previews}${unnamed}`;
}

/** Shows once, after a restart that applied an import. */
export function LibraryImportNotice({ onOpenFolders }: { onOpenFolders: () => void }) {
  const { showToast } = useToast();
  useEffect(() => {
    let active = true;
    api.takeLibraryImport().then((imported) => {
      if (!active || imported === null) return;
      showToast({
        message: libraryImportedMessage(imported),
        durationMs: 30_000,
        ...(imported.failed ? {} : { action: { label: "Open Folders", onClick: onOpenFolders } }),
      });
    }, () => undefined);
    return () => { active = false; };
    // Asked once per start.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return null;
}
