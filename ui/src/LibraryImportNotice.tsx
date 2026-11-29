import { useEffect } from "react";

import { api } from "./api";
import type { LibraryImportedDto } from "./bindings/LibraryImportedDto";
import { useToast } from "./components/Toast";
import { plural } from "./format";
import { activeLanguage, defineMessages, useMessages } from "./i18n";

const messages = defineMessages({
  en: {
    failed: "The library could not be imported. Your previous library is still in use.",
    local: "Use Quick rescan in Folders to find changes without reading unchanged files again.",
    imported: "Library imported.",
    openFolders: "Open Folders",
    otherSystem: (n: number) =>
      `Use Locate folder… in Folders for each of its ${plural(n, "folder")}; unchanged files are not read again.`,
    previews: (n: number) => `Previews for ${plural(n, "image")} are made again as folders are scanned.`,
    unnamed: (n: number) => `${plural(n, "file")} cannot be named on this system and will show as missing.`,
  },
  es: {
    failed: "No se pudo importar la biblioteca. Sigues usando tu biblioteca anterior.",
    local: "Usa Escaneo rápido en Carpetas para detectar cambios sin volver a leer los archivos que siguen iguales.",
    imported: "Biblioteca importada.",
    openFolders: "Abrir Carpetas",
    otherSystem: (n: number) =>
      `Usa Localizar carpeta… en Carpetas para cada una de las ${plural(n, "carpeta")}. `
      + "Solo se vuelven a leer los archivos que cambiaron.",
    previews: (n: number) =>
      `Las vistas previas de ${plural(n, "imagen", "imágenes")} se regeneran al escanear las carpetas.`,
    unnamed: (n: number) => n === 1 ? "1 archivo aparecerá como faltante porque este sistema no admite su nombre."
      : `${plural(n, "archivo")} aparecerán como faltantes porque este sistema no admite sus nombres.`,
  },
});

/** What a library import applied at this start did, and what to do next. */
export function libraryImportedMessage(imported: LibraryImportedDto): string {
  const t = messages[activeLanguage()];
  if (imported.failed)
    return t.failed;
  const next = imported.otherSystem
    ? t.otherSystem(imported.folders)
    : t.local;
  const previews = imported.missingPreviews > 0
    ? t.previews(imported.missingPreviews)
    : "";
  const unnamed = imported.unconvertiblePaths > 0
    ? t.unnamed(imported.unconvertiblePaths)
    : "";
  return [t.imported, next, previews, unnamed].filter(Boolean).join(" ");
}

/** Shows once, after a restart that applied an import. */
export function LibraryImportNotice({ onOpenFolders }: { onOpenFolders: () => void }) {
  const t = useMessages(messages);
  const { showToast } = useToast();
  useEffect(() => {
    let active = true;
    api.takeLibraryImport().then((imported) => {
      if (!active || imported === null) return;
      showToast({
        message: libraryImportedMessage(imported),
        durationMs: 30_000,
        ...(imported.failed ? {} : { action: { label: t.openFolders, onClick: onOpenFolders } }),
      });
    }, () => undefined);
    return () => { active = false; };
    // Asked once per start.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return null;
}
