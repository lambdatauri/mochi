import { useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { LegacyFoldersDto } from "../bindings/LegacyFoldersDto";
import { defineMessages, useMessages } from "../i18n";
import { Dialog } from "./Dialog";

const messages = defineMessages({
  en: {
    failure: "Loupe folders not renamed",
    renameTitle: "Rename Loupe folders?",
    ok: "OK",
    later: "Not now",
    restarting: "Restarting…",
    rename: "Rename and restart",
    failureDetail: "Mochi could not rename the folders it kept from when it was called Loupe, so it is still "
      + "using them. Your library is unchanged.",
    renameDetail: "Mochi was called Loupe and still keeps your library, previews, and models in the Loupe "
      + "folders. Rename them to Mochi? Nothing is copied or deleted, and Mochi restarts to finish.",
  },
  es: {
    failure: "No se pudieron renombrar las carpetas de Loupe",
    renameTitle: "¿Renombrar las carpetas de Loupe?",
    ok: "Aceptar",
    later: "Ahora no",
    restarting: "Reiniciando…",
    rename: "Renombrar y reiniciar",
    failureDetail: "Mochi sigue usando las carpetas de Loupe porque no pudo renombrarlas. "
      + "Tu biblioteca sigue intacta.",
    renameDetail: "Antes Mochi se llamaba Loupe y aún guarda tu biblioteca, vistas previas y modelos en esas "
      + "carpetas. ¿Quieres renombrarlas a Mochi? El cambio conserva todos los archivos en su lugar. "
      + "Mochi se reiniciará para terminar.",
  },
});

/** Once per launch, offer to rename the folders kept from when Mochi was called Loupe. */
export function LegacyFoldersPrompt() {
  const t = useMessages(messages);
  const [folders, setFolders] = useState<LegacyFoldersDto | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    api.legacyFolders().then((value) => { if (active) setFolders(value ?? null); }, () => {});
    return () => { active = false; };
  }, []);

  if (folders?.inUse !== true) return null;
  const close = () => { if (!pending) setFolders(null); };
  const rename = async () => {
    setPending(true);
    setError(null);
    try {
      await api.renameLegacyFolders();
    } catch (reason) {
      setError(errorMessage(reason));
      setPending(false);
    }
  };

  if (folders.renameFailed) {
    return <Dialog title={t.failure} onClose={close}>
      <p>
        {t.failureDetail}
      </p>
      <div className="dialog-actions">
        <button type="button" onClick={close}>{t.ok}</button>
      </div>
    </Dialog>;
  }
  return <Dialog title={t.renameTitle} onClose={close}>
    <p>
      {t.renameDetail}
    </p>
    {error !== null && <p className="warn" role="alert">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={close} disabled={pending}>{t.later}</button>
      <button type="button" className="primary" onClick={() => void rename()} disabled={pending}>
        {pending ? t.restarting : t.rename}
      </button>
    </div>
  </Dialog>;
}
