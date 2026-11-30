import { useCallback, useEffect, useState, type ReactNode } from "react";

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
import { defineMessages, useMessages, type LanguagePreference } from "../i18n";
import type { Theme } from "../types/settings";
import { useSettings } from "../useSettings";
import { LightroomSection } from "./LightroomSection";
import { AnimalPackSection } from "./AnimalPackSection";
import { ScenePackSection } from "./ScenePackSection";

/** The author's support page; Rust opens this same fixed address. */
export const SUPPORT_PAGE = "ko-fi.com/v1nceent";

const messages = defineMessages({
  en: {
    title: "Settings",
    loading: "Loading…",
    cancel: "Cancel",
    filesNeeded: "Files needed",
    checkingFiles: "Checking files…",
    // Appearance
    appearance: "Appearance",
    appearanceHint: "Choose how Mochi looks. System follows your operating system.",
    theme: "Theme",
    themes: { system: "System", light: "Light", dark: "Dark" } satisfies Record<Theme, string>,
    language: "Language",
    languageHint: "The language of Mochi's screens. System follows your operating system.",
    // Shown in their own language so anyone can find theirs.
    languages: { system: "System", en: "English", es: "Español" } satisfies Record<LanguagePreference, string>,
    // AI setup
    and: " and ",
    modelVerified: "Model verified",
    runtimeInstalled: (names: string) => `${names} runtime installed`,
    noNewFiles: "No new AI files were found in that folder.",
    notFound: (names: string) => `Not found in that folder: ${names}. Add them to the same folder and choose it `
      + "again; files already set up are kept.",
    // Model
    modelStates: {
      notInstalled: "Not set up", installed: "Ready", active: "In use",
    } satisfies Record<ModelProfileDto["state"], string>,
    modelActivated: "Model activated. Images already analyzed keep their results.",
    model: "AI model",
    modelHint: "The model that writes descriptions, open-ended tags, and categories. It runs entirely on this "
      + "computer; your photos never leave it.",
    pinned: "Pinned by version and checksum",
    verifiedDownload: "Verified download",
    onDisk: (size: string) => `${size} on disk`,
    download: "Download…",
    useModel: "Use this model",
    downloadAndSetUp: "Download and set up…",
    useMyFiles: "Use files I already have…",
    modelSetupHint: "Mochi downloads the pinned model and the runtimes this computer can use, checks each file "
      + "against its expected checksum, and sets everything up. Already downloaded? Choose the folder that "
      + "holds the files instead.",
    // Hardware
    rate: (rate: string, measured: boolean) =>
      `about ${rate} images/hour ${measured ? "on this computer" : "on the test computer"}`,
    backendChosen: (label: string) => `New images will be analyzed on the ${label}. Existing results are kept.`,
    hardware: "Processing hardware",
    hardwareHint: "Where the AI model runs. The CPU stays available as a fallback.",
    detecting: "Detecting hardware…",
    system: "System",
    processor: "Processor",
    threads: (count: number) => plural(count, "thread"),
    unknown: "Unknown",
    memory: "Memory",
    graphics: "Graphics",
    noNvidia: "No NVIDIA GPU detected",
    notDetected: "Not detected",
    nvidiaGpu: "NVIDIA GPU",
    driver: (version: string) => `driver ${version}`,
    recommendedFor: "Recommended for this computer:",
    recommended: "Recommended",
    unavailable: "Unavailable",
    downloadRuntime: "Download runtime…",
    installFromFolder: "Install from a folder…",
    noReanalysis: "Changing this never re-analyzes images you already analyzed.",
    // Background work
    backgroundWork: "Background work",
    backgroundHint: "How many photos Mochi fingerprints and makes previews for at once, shared between the two. "
      + "More is faster on solid-state drives but leaves less of the computer for other work. Spinning and "
      + "network drives are always read one photo at a time, previews are also limited by free memory, and "
      + "both slow down while AI analysis runs on the processor.",
    photosAtOnce: "Photos processed at once",
    automatic: (count: number) => `Automatic (${count}, about half the processor)`,
    appliesNow: "Changes apply right away, including to work in progress.",
    // Plugins
    pluginQueued: (name: string, count: number) => `${name}: ${plural(count, "image")} queued for analysis.`,
    pluginTagged: (name: string, count: number) => `${name}: ${plural(count, "image")} tagged.`,
    pluginDone: (name: string) => `${name}: every analyzed image that needs it already has a result.`,
    plugins: "Analysis plugins",
    pluginsHint: "Plugins look closer when an analysis finds their subject, and add their own tags. Turning "
      + "one off hides its tags; nothing is analyzed again.",
    queued: (count: number) => `${plural(count, "image")} queued`,
    withResults: (count: number) => `${plural(count, "image")} with results.`,
    usePlugin: (name: string) => `Use ${name}`,
    on: "On",
    runOnAnalyzed: "Run on analyzed images",
    runPlugin: (name: string) => `Run ${name} on analyzed images`,
    // Storage
    folders: {
      cache: {
        title: "Cache folder",
        description: "Previews and thumbnails (stored as compact WebP), and installed AI runtimes. Previews "
          + "can be regenerated from your photos.",
      },
      models: {
        title: "AI models folder",
        description: "Where Mochi keeps the AI models it downloads. Models you set up from your own folder "
          + "stay there.",
      },
    } satisfies Record<StorageKind, { title: string; description: string }>,
    moveStages: {
      waiting: "Waiting for the current preview or image to finish…",
      copying: "Copying and checking files…",
      switching: "Switching to the new folder…",
      restarting: "Restarting Mochi…",
    } as Record<string, string>,
    defaultFolder: "Default",
    customFolder: "Custom",
    folderUnavailable: (cache: boolean) => "The folder you chose is unavailable, so Mochi is using the default "
      + `for now and has paused ${cache ? "previews and categorization" : "categorization"}. Reconnect its `
      + "drive and restart Mochi.",
    change: "Change…",
    changeFolder: (title: string) => `Change ${title.toLowerCase()}`,
    useDefault: "Use default",
    notMoved: (title: string) => `${title} was not moved.`,
    moving: (title: string) => `Moving the ${title.toLowerCase()}`,
    bytesOf: (done: string, total: string) => `${done} of ${total}`,
    moveTitle: (title: string) => `Move the ${title.toLowerCase()}?`,
    from: "From",
    to: "To",
    size: "Size",
    sizeIn: (size: string, files: number) => `${size} in ${plural(files, "file")}`,
    freeThere: "Free there",
    moveExplain: "Mochi pauses previews and categorization, copies every file, checks each copy against its "
      + "original, and then restarts using the new folder. If anything fails or you cancel, nothing changes.",
    removeOld: "Remove the copied files from the old folder afterwards",
    starting: "Starting…",
    moveAndRestart: "Move and restart",
    exported: (path: string, size: string) => `Library exported to ${path} (${size}).`,
    storage: "Storage",
    storageHint: "Where Mochi keeps its files on this computer. Your photos are never moved.",
    dataFolder: "Data folder",
    dataFolderHint: "The library database, settings, and backups. It stays in place.",
    libraryData: "Library data",
    libraryDataHint: "Save a copy of Mochi's database: every indexed file and folder path, camera metadata, AI "
      + "results, your edits and tags, groups, and settings. Previews and AI models are not included. Keep the "
      + "copy private; it lists your folders and file names.",
    exporting: "Exporting…",
    exportLibrary: "Export library…",
    importLibrary: "Import library…",
    importTitle: "Import a library",
    importStaged: (images: number, folders: number) => `The export holds ${plural(images, "image")} in `
      + `${plural(folders, "folder")}. Restart Mochi to replace this library with it. The current library is `
      + "backed up first, in the data folder's backups.",
    restartAndImport: "Restart and import",
    importExplain: "Replace this library with one exported from Mochi, for example on another computer. Its "
      + "images, edits, tags, groups, and AI results come along; this library is backed up first.",
    importOffline: (locate: ReactNode) => <>Previews are made again on this computer. Folders from another
      computer show as offline: use {locate} in Folders for each one, and unchanged files are found by path,
      size, and date without being read again.</>,
    locateFolder: "Locate folder…",
    checking: "Checking…",
    chooseExport: "Choose export…",
    // About
    about: "About",
    aboutText: "Mochi indexes your photography library and describes, tags, and groups your photos with AI "
      + "that runs entirely on this computer. Your originals are never modified, and your photos never leave "
      + "your machine.",
    whyMochi: "Why Mochi?",
    whyMochiText: "Mochi is short for mochuelo, what we call the little owls of Venezuela: small, round-eyed "
      + "birds that see clearly in the dark and miss nothing from their perch. Like a mochuelo, Mochi keeps a "
      + "quiet watch over your photos and notices what is in each one, so you can find it again when you need it.",
    support: "Support Mochi",
    supportText: "Mochi is free and open source under the GNU AGPL-3.0 license. If it saves you time, you can "
      + "buy me a coffee on Ko-fi.",
    supportButton: "Support on Ko-fi",
  },
  es: {
    title: "Ajustes",
    loading: "Cargando…",
    cancel: "Cancelar",
    filesNeeded: "Archivos necesarios",
    checkingFiles: "Revisando archivos…",
    appearance: "Apariencia",
    appearanceHint: "Elige cómo se ve Mochi. Sistema sigue la configuración de tu sistema operativo.",
    theme: "Tema",
    themes: { system: "Sistema", light: "Claro", dark: "Oscuro" },
    language: "Idioma",
    languageHint: "El idioma de las pantallas de Mochi. Sistema sigue el idioma de tu sistema operativo.",
    languages: { system: "Sistema", en: "English", es: "Español" },
    and: " y ",
    modelVerified: "Modelo verificado",
    runtimeInstalled: (names: string) => `Motor ${names} instalado`,
    noNewFiles: "No se encontraron archivos de IA nuevos en esa carpeta.",
    notFound: (names: string) => `No se encontraron en esa carpeta: ${names}. Agrégalos a la misma carpeta y `
      + "vuelve a elegirla; los archivos ya configurados se conservan.",
    modelStates: { notInstalled: "Sin configurar", installed: "Listo", active: "En uso" },
    modelActivated: "Modelo activado. Las imágenes ya analizadas conservan sus resultados.",
    model: "Modelo de IA",
    modelHint: "El modelo que escribe descripciones, etiquetas libres y categorías. Se ejecuta por completo en "
      + "esta computadora; tus fotos nunca salen de ella.",
    pinned: "Fijado por versión y suma de verificación",
    verifiedDownload: "Descarga verificada",
    onDisk: (size: string) => `${size} en disco`,
    download: "Descargar…",
    useModel: "Usar este modelo",
    downloadAndSetUp: "Descargar y configurar…",
    useMyFiles: "Usar archivos que ya tengo…",
    modelSetupHint: "Mochi descarga el modelo fijado y los motores que esta computadora puede usar, compara cada "
      + "archivo con su suma de verificación esperada y deja todo configurado. ¿Ya los descargaste? Elige la "
      + "carpeta que contiene los archivos.",
    rate: (rate: string, measured: boolean) =>
      `unas ${rate} imágenes/hora ${measured ? "en esta computadora" : "en la computadora de prueba"}`,
    backendChosen: (label: string) =>
      `Las imágenes nuevas se analizarán con ${label}. Los resultados existentes se conservan.`,
    hardware: "Hardware de procesamiento",
    hardwareHint: "Dónde se ejecuta el modelo de IA. La CPU sigue disponible como respaldo.",
    detecting: "Detectando hardware…",
    system: "Sistema",
    processor: "Procesador",
    threads: (count: number) => plural(count, "hilo", "hilos"),
    unknown: "Desconocido",
    memory: "Memoria",
    graphics: "Gráficos",
    noNvidia: "No se detectó una GPU NVIDIA",
    notDetected: "No detectados",
    nvidiaGpu: "GPU NVIDIA",
    driver: (version: string) => `controlador ${version}`,
    recommendedFor: "Recomendado para esta computadora:",
    recommended: "Recomendado",
    unavailable: "No disponible",
    downloadRuntime: "Descargar motor…",
    installFromFolder: "Instalar desde una carpeta…",
    noReanalysis: "Cambiar esto nunca vuelve a analizar las imágenes que ya analizaste.",
    backgroundWork: "Trabajo en segundo plano",
    backgroundHint: "Cuántas fotos procesa Mochi a la vez para calcular su huella digital y crear vistas previas, "
      + "compartidas entre ambas tareas. Más es más rápido en unidades de estado sólido, pero deja menos "
      + "computadora para otras cosas. Los discos mecánicos y de red siempre se leen de a una foto, las vistas "
      + "previas también dependen de la memoria libre, y ambas van más lento mientras el análisis de IA usa el "
      + "procesador.",
    photosAtOnce: "Fotos procesadas a la vez",
    automatic: (count: number) => `Automático (${count}, más o menos la mitad del procesador)`,
    appliesNow: "Los cambios se aplican de inmediato, incluso al trabajo en curso.",
    pluginQueued: (name: string, count: number) =>
      `${name}: ${plural(count, "imagen", "imágenes")} en cola para análisis.`,
    pluginTagged: (name: string, count: number) =>
      `${name}: ${plural(count, "imagen etiquetada", "imágenes etiquetadas")}.`,
    pluginDone: (name: string) => `${name}: todas las imágenes analizadas que lo necesitan ya tienen resultado.`,
    plugins: "Complementos de análisis",
    pluginsHint: "Los complementos miran más de cerca cuando un análisis encuentra su tema y agregan sus propias "
      + "etiquetas. Desactivar uno oculta sus etiquetas; no se vuelve a analizar nada.",
    queued: (count: number) => `${plural(count, "imagen", "imágenes")} en cola`,
    withResults: (count: number) => `${plural(count, "imagen", "imágenes")} con resultados.`,
    usePlugin: (name: string) => `Usar ${name}`,
    on: "Activado",
    runOnAnalyzed: "Ejecutar en imágenes analizadas",
    runPlugin: (name: string) => `Ejecutar ${name} en imágenes analizadas`,
    folders: {
      cache: {
        title: "Carpeta de caché",
        description: "Vistas previas y miniaturas (guardadas en WebP compacto) y los motores de IA instalados. "
          + "Las vistas previas se pueden volver a generar a partir de tus fotos.",
      },
      models: {
        title: "Carpeta de modelos de IA",
        description: "Donde Mochi guarda los modelos de IA que descarga. Los modelos que configuraste desde tu "
          + "propia carpeta se quedan ahí.",
      },
    },
    moveStages: {
      waiting: "Esperando a que termine la vista previa o imagen actual…",
      copying: "Copiando y revisando archivos…",
      switching: "Cambiando a la nueva carpeta…",
      restarting: "Reiniciando Mochi…",
    },
    defaultFolder: "Predeterminada",
    customFolder: "Personalizada",
    folderUnavailable: (cache: boolean) => "La carpeta que elegiste no está disponible, así que Mochi usa la "
      + `predeterminada por ahora y pausó ${cache ? "las vistas previas y la categorización" : "la categorización"}. `
      + "Vuelve a conectar su unidad y reinicia Mochi.",
    change: "Cambiar…",
    changeFolder: (title: string) => `Cambiar ${title.toLowerCase()}`,
    useDefault: "Usar predeterminada",
    notMoved: (title: string) => `No se movió la ${title.toLowerCase()}.`,
    moving: (title: string) => `Moviendo la ${title.toLowerCase()}`,
    bytesOf: (done: string, total: string) => `${done} de ${total}`,
    moveTitle: (title: string) => `¿Mover la ${title.toLowerCase()}?`,
    from: "Desde",
    to: "Hacia",
    size: "Tamaño",
    sizeIn: (size: string, files: number) => `${size} en ${plural(files, "archivo", "archivos")}`,
    freeThere: "Libre allí",
    moveExplain: "Mochi pausa las vistas previas y la categorización, copia cada archivo, compara cada copia con "
      + "su original y luego se reinicia usando la nueva carpeta. Si algo falla o cancelas, nada cambia.",
    removeOld: "Quitar después los archivos copiados de la carpeta anterior",
    starting: "Iniciando…",
    moveAndRestart: "Mover y reiniciar",
    exported: (path: string, size: string) => `Biblioteca exportada a ${path} (${size}).`,
    storage: "Almacenamiento",
    storageHint: "Dónde guarda Mochi sus archivos en esta computadora. Tus fotos nunca se mueven.",
    dataFolder: "Carpeta de datos",
    dataFolderHint: "La base de datos de la biblioteca, los ajustes y las copias de seguridad. No se mueve.",
    libraryData: "Datos de la biblioteca",
    libraryDataHint: "Guarda una copia de la base de datos de Mochi: cada ruta de archivo y carpeta indexada, los "
      + "metadatos de cámara, los resultados de IA, tus ediciones y etiquetas, los grupos y los ajustes. No incluye "
      + "vistas previas ni modelos de IA. Mantén la copia en privado; contiene los nombres de tus carpetas y "
      + "archivos.",
    exporting: "Exportando…",
    exportLibrary: "Exportar biblioteca…",
    importLibrary: "Importar biblioteca…",
    importTitle: "Importar una biblioteca",
    importStaged: (images: number, folders: number) => `La exportación contiene `
      + `${plural(images, "imagen", "imágenes")} en ${plural(folders, "carpeta", "carpetas")}. Reinicia Mochi `
      + "para reemplazar esta biblioteca con ella. Primero se hace una copia de seguridad de la biblioteca "
      + "actual, en las copias de seguridad de la carpeta de datos.",
    restartAndImport: "Reiniciar e importar",
    importExplain: "Reemplaza esta biblioteca con una exportada desde Mochi, por ejemplo en otra computadora. "
      + "Sus imágenes, ediciones, etiquetas, grupos y resultados de IA vienen con ella; primero se hace una copia "
      + "de seguridad de esta biblioteca.",
    importOffline: (locate: ReactNode) => <>Las vistas previas se vuelven a crear en esta computadora. Las
      carpetas de otra computadora aparecen desconectadas: usa {locate} en Carpetas para cada una, y los
      archivos sin cambios se encuentran por ruta, tamaño y fecha sin volver a leerlos.</>,
    locateFolder: "Ubicar carpeta…",
    checking: "Revisando…",
    chooseExport: "Elegir exportación…",
    about: "Acerca de",
    aboutText: "Mochi indexa tu biblioteca de fotografías y describe, etiqueta y agrupa tus fotos con IA que se "
      + "ejecuta por completo en esta computadora. Nunca modifica tus originales y tus fotos nunca salen de tu "
      + "equipo.",
    whyMochi: "¿Por qué Mochi?",
    whyMochiText: "Mochi viene de mochuelo, como les decimos en Venezuela a las lechucitas: aves pequeñas, de ojos "
      + "redondos, que ven claro en la oscuridad y no se les escapa nada desde su rama. Como un mochuelo, Mochi "
      + "vigila tus fotos en silencio y se fija en lo que hay en cada una, para que la encuentres cuando la "
      + "necesites.",
    support: "Apoya a Mochi",
    supportText: "Mochi es libre y de código abierto bajo la licencia GNU AGPL-3.0. Si te ahorra tiempo, puedes "
      + "invitarme un café en Ko-fi.",
    supportButton: "Apoyar en Ko-fi",
  },
});

type Strings = (typeof messages)["en"];

const themes: Theme[] = ["system", "light", "dark"];
const languages: LanguagePreference[] = ["system", "en", "es"];

function Appearance() {
  const t = useMessages(messages);
  const { settings, setTheme, setLanguage } = useSettings();
  return (
    <section className="settings-section" aria-labelledby="appearance-title">
      <h2 id="appearance-title">{t.appearance}</h2>
      <p className="muted">{t.appearanceHint}</p>
      <div className="theme-segments" role="radiogroup" aria-label={t.theme}>
        {themes.map((value) => <label key={value} className="theme-segment">
          <input type="radio" name="theme" value={value} checked={settings.theme === value}
            onChange={() => setTheme(value)} />
          <span>{t.themes[value]}</span>
        </label>)}
      </div>
      <h3 id="language-title">{t.language}</h3>
      <p className="muted">{t.languageHint}</p>
      <div className="theme-segments" role="radiogroup" aria-labelledby="language-title">
        {languages.map((value) => <label key={value} className="theme-segment">
          <input type="radio" name="language" value={value} checked={settings.language === value}
            lang={value === "system" ? undefined : value}
            onChange={() => setLanguage(value)} />
          <span lang={value === "system" ? undefined : value}>{t.languages[value]}</span>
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
  const t = useMessages(messages);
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
        found.modelReady ? t.modelVerified : null,
        found.installedRuntimes.length > 0
          ? t.runtimeInstalled(found.installedRuntimes.map((backend) => BACKEND_NAMES[backend]).join(t.and))
          : null,
      ].filter((part) => part !== null);
      showToast({
        message: parts.length > 0 ? `${parts.join(" · ")}.` : t.noNewFiles,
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
  const t = useMessages(messages);
  return <>
    {setup.error?.origin === origin && <p className="form-error" role="alert">{setup.error.message}</p>}
    {setup.busy && setup.progress !== null && (
      <div className="setup-progress" aria-live="polite">
        <span>{setup.progress.description}</span>
        <progress max={setup.progress.total || 1} value={setup.progress.done} />
      </div>
    )}
    {setup.result?.origin === origin && setup.result.result.missing.length > 0 && (
      <p className="notice">{t.notFound(setup.result.result.missing.join(", "))}</p>
    )}
  </>;
}

function ModelSection({ setup, download }: { setup: AiSetup; download: ModelDownload }) {
  const t = useMessages(messages);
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
      showToast({ message: t.modelActivated });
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
      <h2 id="model-title">{t.model}</h2>
      <p className="muted">{t.modelHint}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {profiles === null ? <p className="muted">{t.loading}</p> : (
        <div className="option-cards" role="list">
          {profiles.map((profile) => (
            <div key={profile.id} role="listitem"
              className={profile.state === "active" ? "option-card selected" : "option-card"}>
              <div className="option-card-header">
                <strong>{profile.name}</strong>
                <span className={`status-pill ${profile.state === "notInstalled" ? "idle" : "ok"}`}>
                  {t.modelStates[profile.state]}
                </span>
                {profile.verified && <span className="badge" title={t.pinned}>{t.verifiedDownload}</span>}
              </div>
              <p className="muted">{profile.description}</p>
              <p className="muted">{t.onDisk(formatBytes(profile.sizeBytes))}</p>
              {profile.state === "notInstalled" && <>
                <RequiredFiles files={profile.requiredFiles} summary={t.filesNeeded} />
                <button type="button" disabled={setup.busy || downloading}
                  onClick={() => download.reviewModel(profile.id)}>{t.download}</button>
              </>}
              {profile.state === "installed" && (
                <button type="button" disabled={busy} onClick={() => void activate(profile.id)}>{t.useModel}</button>
              )}
            </div>
          ))}
        </div>
      )}
      <div className="settings-actions">
        <button type="button" className="primary" disabled={setup.busy || downloading}
          onClick={() => download.review()}>{t.downloadAndSetUp}</button>
        <button type="button" disabled={setup.busy || downloading} onClick={() => void setup.locate("model")}>
          {setup.busy ? t.checkingFiles : t.useMyFiles}
        </button>
        <span className="muted">{t.modelSetupHint}</span>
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

function rateText(t: Strings, option: BackendOptionDto): string {
  return t.rate(formatCount(Math.round(option.imagesPerHour)), option.rateSource === "measured");
}

function HardwareSection({ setup, download }: { setup: AiSetup; download: AiDownload }) {
  const t = useMessages(messages);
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
      showToast({ message: t.backendChosen(option.label) });
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setSaving(false);
    }
  };

  const recommended = capabilities?.backends.find((option) => option.recommended);
  return (
    <section className="settings-section" aria-labelledby="hardware-title">
      <h2 id="hardware-title">{t.hardware}</h2>
      <p className="muted">{t.hardwareHint}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {capabilities === null ? <p className="muted">{t.detecting}</p> : <>
        <dl className="facts hardware-facts">
          <dt>{t.system}</dt><dd>{capabilities.os} ({capabilities.architecture})</dd>
          <dt>{t.processor}</dt><dd>{capabilities.logicalCpus === null ? t.unknown
            : t.threads(capabilities.logicalCpus)}</dd>
          <dt>{t.memory}</dt><dd>{capabilities.memoryBytes === null ? t.unknown
            : formatBytes(capabilities.memoryBytes)}</dd>
          <dt>{t.graphics}</dt><dd>{capabilities.gpus.length === 0
            ? capabilities.gpuProbe === "unavailable" ? t.noNvidia : t.notDetected
            : capabilities.gpus.map((gpu, index) => <div key={index}>
              {gpu.name ?? t.nvidiaGpu}
              {gpu.memoryBytes !== null && ` · ${formatBytes(gpu.memoryBytes)}`}
              {gpu.driverVersion !== null && ` · ${t.driver(gpu.driverVersion)}`}
            </div>)}</dd>
        </dl>
        {recommended !== undefined && (
          <p className="notice">
            {t.recommendedFor} <strong>{recommended.label}</strong>.
          </p>
        )}
        <div className="option-cards" role="radiogroup" aria-label={t.hardware}>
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
                  {option.recommended && <span className="status-pill ok">{t.recommended}</span>}
                  {!option.available && <span className="status-pill idle">{t.unavailable}</span>}
                </label>
                {option.reason !== null && <p className="warn">{option.reason}</p>}
                <p className="muted">{rateText(t, option)}</p>
                {option.qualityNote !== null && <p className="muted small">{option.qualityNote}</p>}
                {!option.runtimeInstalled && canInstall(capabilities, option) && <div className="runtime-install">
                  <RequiredFiles files={option.requiredFiles} summary={t.filesNeeded} />
                  <div className="card-actions">
                    <button type="button" className="primary" disabled={setup.busy || download.status?.running === true}
                      onClick={() => download.review(option.backend === "cuda" ? ["cuda", "cpu"] : ["cpu"])}>
                      {t.downloadRuntime}</button>
                    <button type="button" disabled={setup.busy || download.status?.running === true}
                      onClick={() => void setup.locate(option.backend)}>
                      {setup.busy ? t.checkingFiles : t.installFromFolder}</button>
                  </div>
                  <SetupFeedback setup={setup} origin={option.backend} />
                </div>}
              </div>
            );
          })}
        </div>
        <p className="muted small">{t.noReanalysis}</p>
      </>}
    </section>
  );
}

const AUTOMATIC = "automatic";

function IndexingSection() {
  const t = useMessages(messages);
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
      <h2 id="indexing-title">{t.backgroundWork}</h2>
      <p className="muted">{t.backgroundHint}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {hashing !== null && <label className="form-field">{t.photosAtOnce}
        <select value={hashing.streams ?? AUTOMATIC} disabled={saving}
          onChange={(event) => void choose(event.target.value)}>
          <option value={AUTOMATIC}>{t.automatic(hashing.automatic)}</option>
          {Array.from({ length: hashing.max }, (_, index) => index + 1).map((streams) =>
            <option key={streams} value={streams}>{streams}</option>)}
        </select>
      </label>}
      <p className="muted small">{t.appliesNow}</p>
    </section>
  );
}

function pluginRunMessage(t: Strings, name: string, run: { queued: number; computed: number; skipped: number }) {
  if (run.queued > 0) return t.pluginQueued(name, run.queued);
  if (run.computed > 0) return t.pluginTagged(name, run.computed);
  return t.pluginDone(name);
}

function PluginsSection() {
  const t = useMessages(messages);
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
      showToast({ message: pluginRunMessage(t, plugin.name, await api.runAnalysisPlugin(plugin.id)) });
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
      <h2 id="plugins-title">{t.plugins}</h2>
      <p className="muted">{t.pluginsHint}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {plugins !== null && <div className="folder-rows">
        {plugins.map((plugin) => <div className="folder-row" key={plugin.id}>
          <div className="folder-row-text">
            <div className="option-card-header"><strong>{plugin.name}</strong>
              {plugin.pending > 0 && <span className="status-pill">{t.queued(plugin.pending)}</span>}
            </div>
            <p className="muted small">{plugin.summary}: {plugin.tags.join(", ")}.</p>
            <p className="muted small">{t.withResults(plugin.images)}</p>
          </div>
          <div className="card-actions">
            <label className="toggle-field">
              <input type="checkbox" checked={plugin.enabled} disabled={busy !== null}
                aria-label={t.usePlugin(plugin.name)}
                onChange={(event) => void toggle(plugin, event.target.checked)} />
              {t.on}
            </label>
            <button type="button" disabled={busy !== null || !plugin.enabled}
              onClick={() => void run(plugin)}
              aria-label={t.runPlugin(plugin.name)}>{t.runOnAnalyzed}</button>
          </div>
        </div>)}
      </div>}
    </section>
  );
}

function FolderRow({ folder, busy, onChange }: {
  folder: StorageFolderDto; busy: boolean; onChange: (useDefault: boolean) => void;
}) {
  const t = useMessages(messages);
  const kind = folder.kind as StorageKind;
  const text = t.folders[kind];
  return <div className="folder-row">
    <div className="folder-row-text">
      <div className="option-card-header"><strong>{text.title}</strong>
        <span className="status-pill">{folder.isDefault ? t.defaultFolder : t.customFolder}</span></div>
      <code className="folder-path">{folder.path}</code>
      <p className="muted small">{text.description}</p>
      {folder.unavailable && <p className="notice warn-notice" role="alert">
        {t.folderUnavailable(kind === "cache")}
      </p>}
    </div>
    <div className="card-actions">
      <button type="button" disabled={busy || folder.unavailable} onClick={() => onChange(false)}
        aria-label={t.changeFolder(text.title)}>{t.change}</button>
      {!folder.isDefault && <button type="button" disabled={busy || folder.unavailable}
        onClick={() => onChange(true)}>{t.useDefault}</button>}
    </div>
  </div>;
}

function MoveProgress({ status, onCancel }: { status: StorageMoveStatusDto; onCancel: () => void }) {
  const t = useMessages(messages);
  const title = t.folders[status.kind as StorageKind].title;
  if (!status.running) {
    return status.stage === "failed"
      ? <p className="notice warn-notice" role="alert">{t.notMoved(title)} {status.message}</p>
      : null;
  }
  return <div className="download-progress" aria-live="polite">
    <div className="download-progress-header">
      <strong>{t.moving(title)}</strong>
      {(status.stage === "waiting" || status.stage === "copying") &&
        <button type="button" onClick={onCancel}>{t.cancel}</button>}
    </div>
    <span className="muted">{t.moveStages[status.stage] ?? status.stage}</span>
    <progress max={status.totalBytes || 1} value={status.doneBytes} aria-label={t.moving(title)} />
    <span className="muted small">{t.bytesOf(formatBytes(status.doneBytes), formatBytes(status.totalBytes))}</span>
  </div>;
}

function MoveDialog({ plan, onClose, onStarted }: {
  plan: StorageMovePlanDto; onClose: () => void; onStarted: () => void;
}) {
  const t = useMessages(messages);
  const [removeOld, setRemoveOld] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const title = t.folders[plan.kind as StorageKind].title;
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
  return <Dialog title={t.moveTitle(title)} onClose={() => { if (!pending) onClose(); }}>
    <dl className="facts move-facts">
      <dt>{t.from}</dt><dd><code className="folder-path">{plan.from}</code></dd>
      <dt>{t.to}</dt><dd><code className="folder-path">{plan.to}</code></dd>
      <dt>{t.size}</dt><dd>{t.sizeIn(formatBytes(plan.totalBytes), plan.fileCount)}</dd>
      {plan.freeBytes !== null && <><dt>{t.freeThere}</dt><dd>{formatBytes(plan.freeBytes)}</dd></>}
    </dl>
    {plan.warnings.map((warning) => <p key={warning} className="notice warn-notice">{warning}</p>)}
    <p>{t.moveExplain}</p>
    <label className="toggle-field">
      <input type="checkbox" checked={removeOld} onChange={(event) => setRemoveOld(event.target.checked)} />
      {t.removeOld}
    </label>
    {error !== null && <p role="alert" className="form-error">{error}</p>}
    <div className="dialog-actions">
      <button type="button" onClick={onClose} disabled={pending}>{t.cancel}</button>
      <button type="button" className="primary" disabled={pending} onClick={() => void start()}>
        {pending ? t.starting : t.moveAndRestart}</button>
    </div>
  </Dialog>;
}

function StorageSection() {
  const t = useMessages(messages);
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
        showToast({ message: t.exported(exported.path, formatBytes(exported.sizeBytes)) });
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
      <h2 id="storage-title">{t.storage}</h2>
      <p className="muted">{t.storageHint}</p>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
      {storage === null ? error === null && <p className="muted">{t.loading}</p> : <div className="folder-rows">
        <FolderRow folder={storage.cache} busy={busy} onChange={(useDefault) => void choose("cache", useDefault)} />
        <FolderRow folder={storage.models} busy={busy} onChange={(useDefault) => void choose("models", useDefault)} />
        <div className="folder-row">
          <div className="folder-row-text">
            <strong>{t.dataFolder}</strong>
            <code className="folder-path">{storage.dataFolder}</code>
            <p className="muted small">{t.dataFolderHint}</p>
          </div>
        </div>
      </div>}
      {moving !== null && <MoveProgress status={moving} onCancel={() => void api.cancelStorageMove()} />}
    </section>
    <section className="settings-section" aria-labelledby="export-title">
      <h2 id="export-title">{t.libraryData}</h2>
      <p className="muted">{t.libraryDataHint}</p>
      <div className="settings-actions">
        <button type="button" disabled={exporting} onClick={() => void exportLibrary()}>
          {exporting ? t.exporting : t.exportLibrary}</button>
        <button type="button" disabled={importing !== null || busy} onClick={() => setImporting("confirm")}>
          {t.importLibrary}</button>
      </div>
    </section>
    {importing !== null && <Dialog title={t.importTitle}
      onClose={() => { if (importing !== "choosing") void cancelImport(); }}>
      {typeof importing === "object" ? <>
        <p>{t.importStaged(importing.images, importing.folders)}</p>
        <div className="dialog-actions">
          <button type="button" onClick={() => void cancelImport()}>{t.cancel}</button>
          <button type="button" className="primary"
            onClick={() => void api.restartForLibraryImport().catch((reason: unknown) => {
              setError(errorMessage(reason)); setImporting(null);
            })}>{t.restartAndImport}</button>
        </div>
      </> : <>
        <p>{t.importExplain}</p>
        <p className="muted">{t.importOffline(<strong>{t.locateFolder}</strong>)}</p>
        <div className="dialog-actions">
          <button type="button" onClick={() => setImporting(null)} disabled={importing === "choosing"}>
            {t.cancel}</button>
          <button type="button" className="primary" disabled={importing === "choosing"}
            onClick={() => void chooseImport()}>
            {importing === "choosing" ? t.checking : t.chooseExport}</button>
        </div>
      </>}
    </Dialog>}
    {plan !== null && <MoveDialog plan={plan} onClose={() => setPlan(null)}
      onStarted={() => setPlan(null)} />}
  </>;
}

function AboutSection() {
  const t = useMessages(messages);
  const [error, setError] = useState<string | null>(null);
  const openSupport = () => {
    setError(null);
    api.openSupportPage().catch((reason: unknown) => setError(errorMessage(reason)));
  };
  return (
    <section className="settings-section about-section" aria-labelledby="about-title">
      <h2 id="about-title">{t.about}</h2>
      <div className="about-brand">
        <img className="about-mark" src="/mochi.svg" alt="" />
        <p>{t.aboutText}</p>
      </div>
      <h3>{t.whyMochi}</h3>
      <p>{t.whyMochiText}</p>
      <h3>{t.support}</h3>
      <p>{t.supportText}</p>
      <div className="settings-actions">
        <button type="button" className="primary" onClick={openSupport}>{t.supportButton}</button>
        <span className="muted">{SUPPORT_PAGE}</span>
      </div>
      {error !== null && <p className="form-error" role="alert">{error}</p>}
    </section>
  );
}

export function SettingsView() {
  const t = useMessages(messages);
  const setup = useAiSetup();
  const download = useAiDownload(setup.refresh);
  return <section className="page settings-page">
    <h1>{t.title}</h1>
    <Appearance />
    <ScenePackSection />
    <AnimalPackSection />
    <ModelSection setup={setup} download={download} />
    <HardwareSection setup={setup} download={download} />
    <PluginsSection />
    <IndexingSection />
    <LightroomSection />
    <StorageSection />
    <AboutSection />
    {download.dialog}
  </section>;
}
