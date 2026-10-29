import { useEffect, useState } from "react";

import { api, errorMessage } from "../api";
import type { LegacyFoldersDto } from "../bindings/LegacyFoldersDto";
import { Dialog } from "./Dialog";

/** Once per launch, offer to rename the folders kept from when Mochi was called Loupe. */
export function LegacyFoldersPrompt() {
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
    return <Dialog title="Loupe folders not renamed" onClose={close}>
      <p>
        Mochi could not rename the folders it kept from when it was called Loupe, so it is still
        using them. Your library is unchanged.
      </p>
      <div className="dialog-actions">
        <button type="button" onClick={close}>OK</button>
      </div>
    </Dialog>;
  }
  return <Dialog title="Rename Loupe folders?" onClose={close}>
    <p>
      Mochi was called Loupe and still keeps your library, previews, and models in the Loupe
      folders. Rename them to Mochi? Nothing is copied or deleted, and Mochi restarts to finish.
    </p>
    {error !== null && <p className="warn" role="alert">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={close} disabled={pending}>Not now</button>
      <button type="button" className="primary" onClick={() => void rename()} disabled={pending}>
        {pending ? "Restarting…" : "Rename and restart"}
      </button>
    </div>
  </Dialog>;
}
