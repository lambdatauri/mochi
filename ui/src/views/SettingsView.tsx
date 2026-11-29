import { useCallback, useEffect, useState } from "react";

import { api, errorMessage, onAiSetupProgress, onStorageMoveProgress, type StorageKind } from "../api";
import type { AiSetupProgressDto } from "../bindings/AiSetupProgressDto";
import type { AiSetupResultDto } from "../bindings/AiSetupResultDto";
import type { AnalysisPluginDto } from "../bindings/AnalysisPluginDto";
import type { BackendOptionDto } from "../bindings/BackendOptionDto";
import type { HashingSettingsDto } from "../bindings/HashingSettingsDto";
import type { LibraryImportStagedDto } from "../bindings/LibraryImportStagedDto";
import type { ModelProfileDto } from "../bindings/ModelProfileDto";
import type { RequiredFileDto } from "../bindings/RequiredFileDto";
import type { StorageDto } from "../bindings/StorageDto";
import type { StorageFolderDto } from "../bindings/StorageFolderDto";
import type { StorageMovePlanDto } from "../bindings/StorageMovePlanDto";
import type { StorageMoveStatusDto } from "../bindings/StorageMoveStatusDto";
import type { SystemCapabilitiesDto } from "../bindings/SystemCapabilitiesDto";
import { type AiDownload, DownloadProgress, type ModelDownload, useAiDownload } from "../components/AiDownload";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { formatBytes, formatCount, plural } from "../format";
import type { Theme } from "../types/settings";
import { useSettings } from "../useSettings";
import { LightroomSection } from "./LightroomSection";

const themes: { value: Theme; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

const MODEL_STATES: Record<ModelProfileDto["state"], string> = {
  notInstalled: "Not set up",
  installed: "Ready",
  active: "In use",
};

function Appearance() {
  const { settings, setTheme } = useSettings();
  return (
    <section className="settings-section" aria-labelledby="appearance-title">
      <h2 id="appearance-title">Appearance</h2>
      <p className="muted">Choose how Mochi looks. System follows your operating system.</p>
      <div className="theme-segments" role="radiogroup" aria-label="Theme">
        {themes.map(({ value, label }) => <label key={value} className="theme-segment">
          <input type="radio" name="theme" value={value} checked={settings.theme === value}
            onChange={() => setTheme(value)} />
          <span>{label}</span>
        </label>)}
      </div>
    </section>
  );
}

type AiSetup = {
  busy: boolean;
  progress: AiSetupProgressDto | null;
  /** What the last folder check installed and did not find, for the section that asked. */
  result: { origin: string; result: AiSetupResultDto } | null;
  error: { origin: string; message: string } | null;
  locate: (origin: string) => Promise<void>;
  /** Re-read everything after setup changed elsewhere, such as a download. */
  refresh: () => void;
  version: number;
};

const BACKEND_NAMES: Record<string, string> = { cpu: "CPU", cuda: "CUDA" };

/** One folder check for the model and runtimes, shared by every Settings section. */
function useAiSetup(): AiSetup {
  const { showToast } = useToast();
  const { reload } = useSettings();
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<AiSetupProgressDto | null>(null);
  const [result, setResult] = useState<AiSetup["result"]>(null);
  const [error, setError] = useState<AiSetup["error"]>(null);
  const [version, setVersion] = useState(0);

  const locate = async (origin: string) => {
    setBusy(true);
    setError(null);
    setResult(null);
    const unlisten = await onAiSetupProgress(setProgress).catch(() => null);
    try {
      const found = await api.locateAiFiles();
      if (found === null) return;
      setResult({ origin, result: found });
      const parts = [
        found.modelReady ? "Model verified" : null,
        found.installedRuntimes.length > 0
          ? `${found.installedRuntimes.map((backend) => BACKEND_NAMES[backend]).join(" and ")} runtime installed`
          : null,
      ].filter((part) => part !== null);
      showToast({
        message: parts.length > 0 ? `${parts.join(" · ")}.` : "No new AI files were found in that folder.",
      });
      setVersion((current) => current + 1);
      await reload();
    } catch (reason) {
      setError({ origin, message: errorMessage(reason) });
    } finally {
      unlisten?.();
      setProgress(null);
      setBusy(false);
    }
  };

  const refresh = () => {
    setVersion((current) => current + 1);
    void reload().catch(() => undefined);
  };

  return { busy, progress, result, error, locate, refresh, version };
}

function RequiredFiles({ files, summary }: { files: RequiredFileDto[]; summary: string }) {
  if (files.length === 0) return null;
  const total = files.reduce((sum, file) => sum + file.sizeBytes, 0);
  return (
    <details className="required-files">
      <summary>{summary} ({formatBytes(total)})</summary>
      <ul>
        {files.map((file) => <li key={file.fileName}>
          <code>{file.fileName}</code> <span className="muted">· {file.description} · {formatBytes(file.sizeBytes)}</span>
        </li>)}
      </ul>
    </details>
  );
}

function SetupFeedback({ setup, origin }: { setup: AiSetup; origin: string }) {
  return <>
    {setup.error?.origin === origin && <p className="form-error" role="alert">{setup.error.message}</p>}
    {setup.busy && setup.progress !== null && (
      <div className="setup-progress" aria-live="polite">
        <span>{setup.progress.description}</span>
        <progress max={setup.progress.total || 1} value={setup.progress.done} />
      </div>
    )}
    {setup.result?.origin === origin && setup.result.result.missing.length > 0 && (
      <p className="notice">
        Not found in that folder: {setup.result.result.missing.join(", ")}. Add them to the same
        folder and choose it again; files already set up are kept.
      </p>
    )}
  </>;
}

function ModelSection({ setup, download }: { setup: AiSetup; download: ModelDownload }) {
  const { showToast } = useToast();
  const { reload } = useSettings();
  const [profiles, setProfiles] = useState<ModelProfileDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const downloading = download.status?.running === true;
  const load = useCallback(() => {
    api.modelProfiles().then((loaded) => { setProfiles(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  useEffect(load, [load, setup.version]);

  const activate = async (id: string) => {
    setBusy(true);
    try {
      await api.activateModel(id);
      showToast({ message: "Model activated. Images already analyzed keep their results." });
      load();
      await reload();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="settings-section" aria-labelledby="model-title">
      <h2 id="model-title">AI model</h2>
      <p className="muted">
        The model that writes descriptions, open-ended tags, and categories. It runs entirely on this
        computer; your photos never leave it.
      </p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {profiles === null ? <p className="muted">Loading…</p> : (
        <div className="option-cards" role="list">
          {profiles.map((profile) => (
            <div key={profile.id} role="listitem"
              className={profile.state === "active" ? "option-card selected" : "option-card"}>
              <div className="option-card-header">
                <strong>{profile.name}</strong>
                <span className={`status-pill ${profile.state === "notInstalled" ? "idle" : "ok"}`}>
                  {MODEL_STATES[profile.state]}
                </span>
                {profile.verified && <span className="badge" title="Pinned by version and checksum">Verified download</span>}
              </div>
              <p className="muted">{profile.description}</p>
              <p className="muted">{formatBytes(profile.sizeBytes)} on disk</p>
              {profile.state === "notInstalled" && <>
                <RequiredFiles files={profile.requiredFiles} summary="Files needed" />
                <button type="button" disabled={setup.busy || downloading}
                  onClick={() => download.reviewModel(profile.id)}>Download…</button>
              </>}
              {profile.state === "installed" && (
                <button type="button" disabled={busy} onClick={() => void activate(profile.id)}>Use this model</button>
              )}
            </div>
          ))}
        </div>
      )}
      <div className="settings-actions">
        <button type="button" className="primary" disabled={setup.busy || downloading}
          onClick={() => download.review()}>Download and set up…</button>
        <button type="button" disabled={setup.busy || downloading} onClick={() => void setup.locate("model")}>
          {setup.busy ? "Checking files…" : "Use files I already have…"}
        </button>
        <span className="muted">
          Mochi downloads the pinned model and the runtimes this computer can use, checks each
          file against its expected checksum, and sets everything up. Already downloaded? Choose
          the folder that holds the files instead.
        </span>
      </div>
      <DownloadProgress status={download.status} />
      <SetupFeedback setup={setup} origin="model" />
    </section>
  );
}

/** CUDA files only help on a machine that can run CUDA at all. */
function canInstall(capabilities: SystemCapabilitiesDto, option: BackendOptionDto): boolean {
  return option.backend === "cpu" || capabilities.gpus.length > 0;
}

function rateText(option: BackendOptionDto): string {
  const rate = `about ${formatCount(Math.round(option.imagesPerHour))} images/hour`;
  return option.rateSource === "measured" ? `${rate} on this computer` : `${rate} on the test computer`;
}

function HardwareSection({ setup, download }: { setup: AiSetup; download: AiDownload }) {
  const { settings, setBackend } = useSettings();
  const { showToast } = useToast();
  const [capabilities, setCapabilities] = useState<SystemCapabilitiesDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let active = true;
    api.capabilities().then((loaded) => { if (active) { setCapabilities(loaded); setError(null); } },
      (reason: unknown) => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, [setup.version]);

  const choose = async (option: BackendOptionDto) => {
    if (option.backend === settings.backend) return;
    setSaving(true);
    try {
      await setBackend(option.backend);
      showToast({ message: `New images will be analyzed on the ${option.label}. Existing results are kept.` });
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setSaving(false);
    }
  };

  const recommended = capabilities?.backends.find((option) => option.recommended);
  return (
    <section className="settings-section" aria-labelledby="hardware-title">
      <h2 id="hardware-title">Processing hardware</h2>
      <p className="muted">Where the AI model runs. The CPU stays available as a fallback.</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {capabilities === null ? <p className="muted">Detecting hardware…</p> : <>
        <dl className="facts hardware-facts">
          <dt>System</dt><dd>{capabilities.os} ({capabilities.architecture})</dd>
          <dt>Processor</dt><dd>{capabilities.logicalCpus === null ? "Unknown"
            : plural(capabilities.logicalCpus, "thread")}</dd>
          <dt>Memory</dt><dd>{capabilities.memoryBytes === null ? "Unknown" : formatBytes(capabilities.memoryBytes)}</dd>
          <dt>Graphics</dt><dd>{capabilities.gpus.length === 0
            ? capabilities.gpuProbe === "unavailable" ? "No NVIDIA GPU detected" : "Not detected"
            : capabilities.gpus.map((gpu, index) => <div key={index}>
              {gpu.name ?? "NVIDIA GPU"}
              {gpu.memoryBytes !== null && ` · ${formatBytes(gpu.memoryBytes)}`}
              {gpu.driverVersion !== null && ` · driver ${gpu.driverVersion}`}
            </div>)}</dd>
        </dl>
        {recommended !== undefined && (
          <p className="notice">
            Recommended for this computer: <strong>{recommended.label}</strong>.
          </p>
        )}
        <div className="option-cards" role="radiogroup" aria-label="Processing hardware">
          {capabilities.backends.map((option) => {
            const checked = settings.backend === option.backend;
            return (
              <div key={option.backend}
                className={`option-card${checked ? " selected" : ""}${option.available ? "" : " unavailable"}`}>
                <label className="option-card-header">
                  <input type="radio" name="backend" value={option.backend} checked={checked}
                    disabled={saving || (!option.available && !checked)}
                    onChange={() => void choose(option)} />
                  <strong>{option.label}</strong>
                  {option.recommended && <span className="status-pill ok">Recommended</span>}
                  {!option.available && <span className="status-pill idle">Unavailable</span>}
                </label>
                {option.reason !== null && <p className="warn">{option.reason}</p>}
                <p className="muted">{rateText(option)}</p>
                {option.qualityNote !== null && <p className="muted small">{option.qualityNote}</p>}
                {!option.runtimeInstalled && canInstall(capabilities, option) && <div className="runtime-install">
                  <RequiredFiles files={option.requiredFiles} summary="Files needed" />
                  <div className="card-actions">
                    <button type="button" className="primary" disabled={setup.busy || download.status?.running === true}
                      onClick={() => download.review(option.backend === "cuda" ? ["cuda", "cpu"] : ["cpu"])}>
                      Download runtime…</button>
                    <button type="button" disabled={setup.busy || download.status?.running === true}
                      onClick={() => void setup.locate(option.backend)}>
                      {setup.busy ? "Checking files…" : "Install from a folder…"}</button>
                  </div>
                  <SetupFeedback setup={setup} origin={option.backend} />
                </div>}
              </div>
            );
          })}
        </div>
        <p className="muted small">Changing this never re-analyzes images you already analyzed.</p>
      </>}
    </section>
  );
}

const AUTOMATIC = "automatic";

function IndexingSection() {
  const [hashing, setHashing] = useState<HashingSettingsDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let active = true;
    api.hashingSettings().then((loaded) => { if (active) setHashing(loaded); },
      (reason: unknown) => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, []);

  const choose = async (value: string) => {
    setSaving(true);
    try {
      setHashing(await api.setHashStreams(value === AUTOMATIC ? null : Number(value)));
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="settings-section" aria-labelledby="indexing-title">
      <h2 id="indexing-title">Background work</h2>
      <p className="muted">How many photos Mochi fingerprints and makes previews for at once,
        shared between the two. More is faster on solid-state drives but leaves less of the
        computer for other work. Spinning and network drives are always read one photo at a time,
        previews are also limited by free memory, and both slow down while AI analysis runs on
        the processor.</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {hashing !== null && <label className="form-field">Photos processed at once
        <select value={hashing.streams ?? AUTOMATIC} disabled={saving}
          onChange={(event) => void choose(event.target.value)}>
          <option value={AUTOMATIC}>Automatic ({hashing.automatic}, about half the processor)</option>
          {Array.from({ length: hashing.max }, (_, index) => index + 1).map((streams) =>
            <option key={streams} value={streams}>{streams}</option>)}
        </select>
      </label>}
      <p className="muted small">Changes apply right away, including to work in progress.</p>
    </section>
  );
}

function pluginRunMessage(name: string, run: { queued: number; computed: number; skipped: number }): string {
  if (run.queued > 0) return `${name}: ${plural(run.queued, "image")} queued for analysis.`;
  if (run.computed > 0) return `${name}: ${plural(run.computed, "image")} tagged.`;
  return `${name}: every analyzed image that needs it already has a result.`;
}

function PluginsSection() {
  const { showToast } = useToast();
  const [plugins, setPlugins] = useState<AnalysisPluginDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    api.analysisPlugins().then((loaded) => { if (active) setPlugins(loaded); },
      (reason: unknown) => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, []);

  const toggle = async (plugin: AnalysisPluginDto, enabled: boolean) => {
    setBusy(plugin.id);
    try {
      setPlugins(await api.setAnalysisPluginEnabled(plugin.id, enabled));
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(null);
    }
  };

  const run = async (plugin: AnalysisPluginDto) => {
    setBusy(plugin.id);
    try {
      showToast({ message: pluginRunMessage(plugin.name, await api.runAnalysisPlugin(plugin.id)) });
      setPlugins(await api.analysisPlugins());
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="settings-section" aria-labelledby="plugins-title">
      <h2 id="plugins-title">Analysis plugins</h2>
      <p className="muted">Plugins look closer when an analysis finds their subject, and add
        their own tags. Turning one off hides its tags; nothing is analyzed again.</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {plugins !== null && <div className="folder-rows">
        {plugins.map((plugin) => <div className="folder-row" key={plugin.id}>
          <div className="folder-row-text">
            <div className="option-card-header"><strong>{plugin.name}</strong>
              {plugin.pending > 0 && <span className="status-pill">{plural(plugin.pending, "image")} queued</span>}
            </div>
            <p className="muted small">{plugin.summary}: {plugin.tags.join(", ")}.</p>
            <p className="muted small">{plural(plugin.images, "image")} with results.</p>
          </div>
          <div className="card-actions">
            <label className="toggle-field">
              <input type="checkbox" checked={plugin.enabled} disabled={busy !== null}
                aria-label={`Use ${plugin.name}`}
                onChange={(event) => void toggle(plugin, event.target.checked)} />
              On
            </label>
            <button type="button" disabled={busy !== null || !plugin.enabled}
              onClick={() => void run(plugin)}
              aria-label={`Run ${plugin.name} on analyzed images`}>Run on analyzed images</button>
          </div>
        </div>)}
      </div>}
    </section>
  );
}

const FOLDER_TEXT: Record<StorageKind, { title: string; description: string }> = {
  cache: {
    title: "Cache folder",
    description: "Previews and thumbnails (stored as compact WebP), and installed AI runtimes. Previews can be regenerated from your photos.",
  },
  models: {
    title: "AI models folder",
    description: "Where Mochi keeps the AI models it downloads. Models you set up from your own folder stay there.",
  },
};

const MOVE_STAGES: Record<string, string> = {
  waiting: "Waiting for the current preview or image to finish…",
  copying: "Copying and checking files…",
  switching: "Switching to the new folder…",
  restarting: "Restarting Mochi…",
};

function FolderRow({ folder, busy, onChange }: {
  folder: StorageFolderDto; busy: boolean; onChange: (useDefault: boolean) => void;
}) {
  const kind = folder.kind as StorageKind;
  const text = FOLDER_TEXT[kind];
  return <div className="folder-row">
    <div className="folder-row-text">
      <div className="option-card-header"><strong>{text.title}</strong>
        <span className="status-pill">{folder.isDefault ? "Default" : "Custom"}</span></div>
      <code className="folder-path">{folder.path}</code>
      <p className="muted small">{text.description}</p>
      {folder.unavailable && <p className="notice warn-notice" role="alert">
        The folder you chose is unavailable, so Mochi is using the default for now and has
        paused {kind === "cache" ? "previews and categorization" : "categorization"}. Reconnect
        its drive and restart Mochi.
      </p>}
    </div>
    <div className="card-actions">
      <button type="button" disabled={busy || folder.unavailable} onClick={() => onChange(false)}
        aria-label={`Change ${text.title.toLowerCase()}`}>Change…</button>
      {!folder.isDefault && <button type="button" disabled={busy || folder.unavailable}
        onClick={() => onChange(true)}>Use default</button>}
    </div>
  </div>;
}

function MoveProgress({ status, onCancel }: { status: StorageMoveStatusDto; onCancel: () => void }) {
  const title = FOLDER_TEXT[status.kind as StorageKind].title;
  if (!status.running) {
    return status.stage === "failed"
      ? <p className="notice warn-notice" role="alert">{title} was not moved. {status.message}</p>
      : null;
  }
  return <div className="download-progress" aria-live="polite">
    <div className="download-progress-header">
      <strong>Moving the {title.toLowerCase()}</strong>
      {(status.stage === "waiting" || status.stage === "copying") &&
        <button type="button" onClick={onCancel}>Cancel</button>}
    </div>
    <span className="muted">{MOVE_STAGES[status.stage] ?? status.stage}</span>
    <progress max={status.totalBytes || 1} value={status.doneBytes}
      aria-label={`Moving the ${title.toLowerCase()}`} />
    <span className="muted small">{formatBytes(status.doneBytes)} of {formatBytes(status.totalBytes)}</span>
  </div>;
}

function MoveDialog({ plan, onClose, onStarted }: {
  plan: StorageMovePlanDto; onClose: () => void; onStarted: () => void;
}) {
  const [removeOld, setRemoveOld] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const title = FOLDER_TEXT[plan.kind as StorageKind].title.toLowerCase();
  const start = async () => {
    setPending(true);
    setError(null);
    try {
      await api.startStorageMove(plan.id, removeOld);
      onStarted();
    } catch (reason) {
      setError(errorMessage(reason));
      setPending(false);
    }
  };
  return <Dialog title={`Move the ${title}?`} onClose={() => { if (!pending) onClose(); }}>
    <dl className="facts move-facts">
      <dt>From</dt><dd><code className="folder-path">{plan.from}</code></dd>
      <dt>To</dt><dd><code className="folder-path">{plan.to}</code></dd>
      <dt>Size</dt><dd>{formatBytes(plan.totalBytes)} in {plural(plan.fileCount, "file")}</dd>
      {plan.freeBytes !== null && <><dt>Free there</dt><dd>{formatBytes(plan.freeBytes)}</dd></>}
    </dl>
    {plan.warnings.map((warning) => <p key={warning} className="notice warn-notice">{warning}</p>)}
    <p>
      Mochi pauses previews and categorization, copies every file, checks each copy against its
      original, and then restarts using the new folder. If anything fails or you cancel, nothing
      changes.
    </p>
    <label className="toggle-field">
      <input type="checkbox" checked={removeOld} onChange={(event) => setRemoveOld(event.target.checked)} />
      Remove the copied files from the old folder afterwards
    </label>
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>Cancel</button>
      <button type="button" className="primary" disabled={pending} onClick={() => void start()}>
        {pending ? "Starting…" : "Move and restart"}</button>
    </div>
  </Dialog>;
}

function StorageSection() {
  const { showToast } = useToast();
  const [storage, setStorage] = useState<StorageDto | null>(null);
  const [moving, setMoving] = useState<StorageMoveStatusDto | null>(null);
  const [plan, setPlan] = useState<StorageMovePlanDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [importing, setImporting] = useState<"confirm" | "choosing" | LibraryImportStagedDto | null>(null);

  useEffect(() => {
    let active = true;
    api.storage().then((loaded) => { if (active) { setStorage(loaded); setMoving(loaded.moving); } },
      (reason: unknown) => { if (active) setError(errorMessage(reason)); });
    const unlisten = onStorageMoveProgress((status) => { if (active) setMoving(status); });
    return () => { active = false; void unlisten.then((stop) => stop()); };
  }, []);

  const choose = async (kind: StorageKind, useDefault: boolean) => {
    setChecking(true);
    setError(null);
    try {
      const planned = await api.planStorageMove(kind, useDefault);
      if (planned !== null) setPlan(planned);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setChecking(false);
    }
  };

  const exportLibrary = async () => {
    setExporting(true);
    setError(null);
    try {
      const exported = await api.exportDatabase();
      if (exported !== null)
        showToast({ message: `Library exported to ${exported.path} (${formatBytes(exported.sizeBytes)}).` });
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setExporting(false);
    }
  };

  const chooseImport = async () => {
    setImporting("choosing");
    setError(null);
    try {
      const staged = await api.importLibrary();
      setImporting(staged ?? "confirm");
    } catch (reason) {
      setError(errorMessage(reason));
      setImporting(null);
    }
  };
  const cancelImport = async () => {
    const staged = importing !== null && typeof importing === "object";
    setImporting(null);
    if (staged) await api.cancelLibraryImport().catch((reason: unknown) => setError(errorMessage(reason)));
  };

  const busy = checking || moving?.running === true;
  return <>
    <section className="settings-section" aria-labelledby="storage-title">
      <h2 id="storage-title">Storage</h2>
      <p className="muted">Where Mochi keeps its files on this computer. Your photos are never moved.</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {storage === null ? error === null && <p className="muted">Loading…</p> : <div className="folder-rows">
        <FolderRow folder={storage.cache} busy={busy} onChange={(useDefault) => void choose("cache", useDefault)} />
        <FolderRow folder={storage.models} busy={busy} onChange={(useDefault) => void choose("models", useDefault)} />
        <div className="folder-row">
          <div className="folder-row-text">
            <strong>Data folder</strong>
            <code className="folder-path">{storage.dataFolder}</code>
            <p className="muted small">The library database, settings, and backups. It stays in place.</p>
          </div>
        </div>
      </div>}
      {moving !== null && <MoveProgress status={moving} onCancel={() => void api.cancelStorageMove()} />}
    </section>
    <section className="settings-section" aria-labelledby="export-title">
      <h2 id="export-title">Library data</h2>
      <p className="muted">
        Save a copy of Mochi's database: every indexed file and folder path, camera metadata, AI
        results, your edits and tags, groups, and settings. Previews and AI models are not
        included. Keep the copy private; it lists your folders and file names.
      </p>
      <div className="settings-actions">
        <button type="button" disabled={exporting} onClick={() => void exportLibrary()}>
          {exporting ? "Exporting…" : "Export library…"}</button>
        <button type="button" disabled={importing !== null || busy} onClick={() => setImporting("confirm")}>
          Import library…</button>
      </div>
    </section>
    {importing !== null && <Dialog title="Import a library"
      onClose={() => { if (importing !== "choosing") void cancelImport(); }}>
      {typeof importing === "object" ? <>
        <p>
          The export holds {plural(importing.images, "image")} in {plural(importing.folders, "folder")}.
          Restart Mochi to replace this library with it. The current library is backed up first,
          in the data folder's backups.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => void cancelImport()}>Cancel</button>
          <button type="button" className="primary"
            onClick={() => void api.restartForLibraryImport().catch((reason: unknown) => {
              setError(errorMessage(reason)); setImporting(null);
            })}>Restart and import</button>
        </div>
      </> : <>
        <p>
          Replace this library with one exported from Mochi, for example on another computer. Its
          images, edits, tags, groups, and AI results come along; this library is backed up first.
        </p>
        <p className="muted">
          Previews are made again on this computer. Folders from another computer show as
          offline: use <strong>Locate folder…</strong> in Folders for each one, and unchanged files
          are found by path, size, and date without being read again.
        </p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setImporting(null)} disabled={importing === "choosing"}>Cancel</button>
          <button type="button" className="primary" disabled={importing === "choosing"}
            onClick={() => void chooseImport()}>
            {importing === "choosing" ? "Checking…" : "Choose export…"}</button>
        </div>
      </>}
    </Dialog>}
    {plan !== null && <MoveDialog plan={plan} onClose={() => setPlan(null)}
      onStarted={() => setPlan(null)} />}
  </>;
}

export function SettingsView() {
  const setup = useAiSetup();
  const download = useAiDownload(setup.refresh);
  return <section className="page settings-page">
    <h1>Settings</h1>
    <Appearance />
    {/* Vision packs parked; see issue #11. ScenePackSection and AnimalPackSection stay tested. */}
    <ModelSection setup={setup} download={download} />
    <HardwareSection setup={setup} download={download} />
    <PluginsSection />
    <IndexingSection />
    <LightroomSection />
    <StorageSection />
    {download.dialog}
  </section>;
}
