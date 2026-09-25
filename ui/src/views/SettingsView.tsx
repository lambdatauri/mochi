import { useCallback, useEffect, useState } from "react";

import { api, errorMessage, onAiSetupProgress } from "../api";
import type { AiSetupProgressDto } from "../bindings/AiSetupProgressDto";
import type { BackendOptionDto } from "../bindings/BackendOptionDto";
import type { ModelProfileDto } from "../bindings/ModelProfileDto";
import type { SystemCapabilitiesDto } from "../bindings/SystemCapabilitiesDto";
import { useToast } from "../components/Toast";
import { formatBytes, formatCount, plural } from "../format";
import type { Theme } from "../types/settings";
import { useSettings } from "../useSettings";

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
      <p className="muted">Choose how Loupe looks. System follows your operating system.</p>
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

function ModelSection({ onChanged }: { onChanged: () => void }) {
  const { showToast } = useToast();
  const { reload } = useSettings();
  const [profiles, setProfiles] = useState<ModelProfileDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<AiSetupProgressDto | null>(null);

  const load = useCallback(() => {
    api.modelProfiles().then((loaded) => { setProfiles(loaded); setError(null); },
      (reason: unknown) => setError(errorMessage(reason)));
  }, []);
  useEffect(load, [load]);

  const locate = async () => {
    setBusy(true);
    setError(null);
    const unlisten = await onAiSetupProgress(setProgress).catch(() => null);
    try {
      const result = await api.locateAiFiles();
      if (result === null) return;
      const parts = [
        result.modelReady ? "Model verified" : null,
        result.installedRuntimes.length > 0
          ? `${result.installedRuntimes.map((backend) => backend.toUpperCase()).join(" and ")} runtime installed`
          : null,
      ].filter((part) => part !== null);
      showToast({
        message: parts.length > 0 ? `${parts.join(" · ")}.` : "No new AI files were found in that folder.",
      });
      if (result.missing.length > 0 && !result.modelReady) {
        setError(`Not found in that folder: ${result.missing.join(", ")}.`);
      }
      load();
      onChanged();
      await reload();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      unlisten?.();
      setProgress(null);
      setBusy(false);
    }
  };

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
        The model that writes descriptions, tags, and categories. It runs entirely on this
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
              {profile.state === "installed" && (
                <button type="button" disabled={busy} onClick={() => void activate(profile.id)}>Use this model</button>
              )}
            </div>
          ))}
        </div>
      )}
      <div className="settings-actions">
        <button type="button" className="primary" disabled={busy} onClick={() => void locate()}>
          {busy ? "Checking files…" : "Locate model files…"}
        </button>
        <span className="muted">
          Choose the folder with the downloaded model, projector, and runtime files. Each file is
          checked against its expected checksum before it is used.
        </span>
      </div>
      {progress !== null && (
        <div className="setup-progress" aria-live="polite">
          <span>{progress.description}</span>
          <progress max={progress.total || 1} value={progress.done} />
        </div>
      )}
      <p className="muted small">More models will be available later.</p>
    </section>
  );
}

function rateText(option: BackendOptionDto): string {
  const rate = `about ${formatCount(Math.round(option.imagesPerHour))} images/hour`;
  return option.rateSource === "measured" ? `${rate} on this computer` : `${rate} on the test computer`;
}

function HardwareSection({ version }: { version: number }) {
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
  }, [version]);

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
              <label key={option.backend}
                className={`option-card${checked ? " selected" : ""}${option.available ? "" : " unavailable"}`}>
                <div className="option-card-header">
                  <input type="radio" name="backend" value={option.backend} checked={checked}
                    disabled={saving || (!option.available && !checked)}
                    onChange={() => void choose(option)} />
                  <strong>{option.label}</strong>
                  {option.recommended && <span className="status-pill ok">Recommended</span>}
                  {!option.available && <span className="status-pill idle">Unavailable</span>}
                </div>
                {option.reason !== null && <p className="warn">{option.reason}</p>}
                <p className="muted">{rateText(option)}</p>
                {option.qualityNote !== null && <p className="muted small">{option.qualityNote}</p>}
              </label>
            );
          })}
        </div>
        <p className="muted small">Changing this never re-analyzes images you already analyzed.</p>
      </>}
    </section>
  );
}

export function SettingsView() {
  const [version, setVersion] = useState(0);
  return <section className="page settings-page">
    <h1>Settings</h1>
    <Appearance />
    <ModelSection onChanged={() => setVersion((current) => current + 1)} />
    <HardwareSection version={version} />
  </section>;
}
