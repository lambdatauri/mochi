// Page copy lives here so it can be edited without touching layout code.
// Keep claims in line with README.md: do not list a platform as supported
// until its installer and end-to-end smoke tests pass (AGENTS.md).
//
// Every string exists in English and Spanish (neutral Latin American, informal
// "tú", matching the app's Spanish from ADR 0042). TypeScript requires the
// Spanish object to have every key the English one has.

import type { Os } from "./releases";

export const REPO = "lambdatauri/mochi";
export const REPO_URL = `https://github.com/${REPO}`;
export const RELEASES_URL = `${REPO_URL}/releases`;
export const KOFI_URL = "https://ko-fi.com/v1nceent";
export const AUTHOR_SITE_URL = "https://v1nceent.com";

export type Lang = "en" | "es";
export const LANGS: Lang[] = ["en", "es"];
export const LANG_LABEL: Record<Lang, string> = { en: "English", es: "Español" };


export interface Screenshot {
  /** Path under site/public/. */
  src: string;
  alt: string;
  caption: string;
  width: number;
  height: number;
}

export interface Item {
  title: string;
  body: string;
}

export interface Step extends Item {
  detail: string;
}

export interface Editor {
  name: string;
  how: string;
  body: string;
}

export interface Content {
  meta: { title: string; description: string };
  nav: {
    howItWorks: string;
    files: string;
    editors: string;
    features: string;
    privacy: string;
    about: string;
    download: string;
    language: string;
  };
  hero: { title: string; body: string; howItWorks: string; tagline: string };
  /** The first entry is the hero image; the rest appear in the tour section. */
  screenshots: Screenshot[];
  how: { eyebrow: string; title: string; intro: string; steps: Step[] };
  files: {
    eyebrow: string;
    title: string;
    intro: string;
    libraryLabel: string;
    libraryTitle: string;
    libraryItems: string[];
    libraryNote: string;
    mochiLabel: string;
    mochiTitle: string;
    mochiItems: string[];
    mochiNote: string;
    points: Item[];
  };
  editors: { eyebrow: string; title: string; intro: string; list: Editor[]; note: string };
  tour: { eyebrow: string; title: string };
  features: { eyebrow: string; title: string; list: Item[] };
  privacy: { eyebrow: string; title: string; lead: string; points: string[] };
  about: {
    eyebrow: string;
    title: string;
    madeWith: string;
    madeWithBody: string;
    siteLink: string;
    whyTitle: string;
    whyBody: string;
    supportTitle: string;
    supportBody: string;
    supportButton: string;
  };
  download: {
    eyebrow: string;
    title: string;
    intro: string;
    button: string;
    buttonFor: (os: string) => string;
    yourSystem: string;
    notAvailable: string;
    preview: string;
    unreachable: string;
    allBuilds: string;
    releasesLink: string;
    unsigned: string;
    requirements: Record<Os, string>;
  };
  footer: { license: string; source: string; docs: string; issues: string; releases: string; madeBy: string };
}

const en: Content = {
  meta: {
    title: "Mochi — find and organize your RAW photos with local AI",
    description:
      "Free, open-source companion for your RAW and DNG library. Search, group, and describe photos with AI that runs on your computer. Originals are never moved or modified; open picks in Lightroom Classic or LightCraft.",
  },
  nav: {
    howItWorks: "How it works",
    files: "Your files",
    editors: "Editors",
    features: "Features",
    privacy: "Privacy",
    about: "About",
    download: "Download",
    language: "Language",
  },
  hero: {
    title: "Find and organize your RAW photos with local AI",
    body: "Mochi indexes your RAW and DNG library where it already lives, builds fast previews, and describes every photo with a vision model that runs on your own computer. Your originals are never moved, never changed, and never leave your disk.",
    howItWorks: "See how it works",
    tagline: "Free and open source · AGPL-3.0 · Early preview for Windows 11",
  },
  screenshots: [
    {
      src: "screenshots/sequences.webp",
      alt: "Mochi showing detected sequences of night-sky and aurora photos",
      caption: "Sequences: timelapses and bursts found from capture times.",
      width: 1600,
      height: 1000,
    },
  ],
  how: {
    eyebrow: "How it works",
    title: "From a folder of RAW files to a searchable library",
    intro:
      "Mochi does the slow work in the background, in bounded batches, and picks up where it left off after a restart.",
    steps: [
      {
        title: "Add your folders",
        body: "Point Mochi at the folders that hold your RAW, DNG, and TIFF files: internal drives, external disks, or both.",
        detail: "Nothing is copied or moved. Your folders stay organized exactly the way you left them.",
      },
      {
        title: "Fingerprint every file",
        body: "Each file is hashed in full with BLAKE3. Byte-identical copies in different folders become one image with several locations.",
        detail: "Renames and moves keep their history, and duplicate copies are never analyzed twice.",
      },
      {
        title: "Build fast previews",
        body: "LibRaw decodes your RAW files in a separate worker process and writes compact WebP previews into Mochi's own folder.",
        detail: "A corrupt file can crash the worker, never the app. Your originals are only read.",
      },
      {
        title: "Describe with local AI",
        body: "A vision model running on your own CPU or NVIDIA GPU writes a description, tags, and categories for the images you choose.",
        detail: "Your edits sit on top of the AI's results, so re-running analysis never overwrites them.",
      },
      {
        title: "Search, group, and hand off",
        body: "Search by words, dates, camera, lens, and exposure. Build groups, review duplicates and sequences, then open your picks in your editor.",
        detail: "Lightroom Classic, LightCraft, Photoshop, and PhotoCraft open the originals where they are.",
      },
    ],
  },
  files: {
    eyebrow: "Your files stay put",
    title: "Your RAW files never move. Mochi keeps its work in its own folder.",
    intro:
      "Mochi is a companion to the way you already store photos, not a new place to put them. It reads your library and writes everything it learns somewhere else.",
    libraryLabel: "Read only",
    libraryTitle: "Your photo library",
    libraryItems: ["D:\\Photos\\2025\\Iceland\\", "  DSC_0412.NEF", "  DSC_0413.NEF", "  DSC_0413.xmp"],
    libraryNote: "Same folders, same names, same bytes. Mochi only reads them.",
    mochiLabel: "Created by Mochi",
    mochiTitle: "Mochi's own folders",
    mochiItems: ["Mochi\\", "  library.sqlite  searchable index", "  previews\\       WebP previews", "  models\\         local AI, optional"],
    mochiNote: "Previews can be rebuilt at any time. Move or clear them, and your photos are unaffected.",
    points: [
      {
        title: "Nothing is moved, copied, or renamed",
        body: "Your RAW files stay on the drive and in the folder where you saved them. Keep your own folder structure; Mochi follows it.",
      },
      {
        title: "No RAW file is ever modified",
        body: "Mochi never writes into RAW, DNG, JPEG, or TIFF files and never embeds metadata in them. Every original keeps its exact bytes.",
      },
      {
        title: "A searchable database beside, not inside",
        body: "Descriptions, tags, groups, and capture details live in Mochi's own SQLite database, so search is instant even when a disk is unplugged.",
      },
      {
        title: "A companion, not a replacement",
        body: "Mochi helps you find and gather photos. Editing stays in the tools you already use, opened on the same original files.",
      },
    ],
  },
  editors: {
    eyebrow: "Works with your editor",
    title: "Pick photos in Mochi, edit them where you always do",
    intro:
      "Find the shots you want with search, sequences, and groups, then send the whole selection to your editor in one step. Editors open the original files in place, so nothing is duplicated and your edits stay with your editor.",
    list: [
      {
        name: "Lightroom Classic",
        how: "Collection, by reference",
        body: "An opt-in Mochi plug-in uses Adobe's Lightroom SDK to add the originals to a collection without copying them. Mochi never opens your .lrcat catalog.",
      },
      {
        name: "LightCraft",
        how: "Album, added in place",
        body: "Mochi starts LightCraft on a separate Mochi library and adds the group as an album, so the library you normally open stays exactly as it was.",
      },
      {
        name: "Photoshop and PhotoCraft",
        how: "Open selected images",
        body: "Open one image or a selection straight from Mochi, from the original file on disk.",
      },
    ],
    note: "Mochi only adds photos to the editor; edits made there are not sent back. Editor integrations are in early preview.",
  },
  tour: { eyebrow: "Tour", title: "A closer look" },
  features: {
    eyebrow: "Features",
    title: "Built for photographers with big libraries",
    list: [
      {
        title: "One image, many copies",
        body: "Full-file hashing finds byte-identical photos across folders and disks, and reuses their previews and analysis.",
      },
      {
        title: "Search that understands photos",
        body: "Text search over AI descriptions and tags, plus filters for capture date, camera, lens, aperture, shutter, ISO, and groups.",
      },
      {
        title: "Groups with tags",
        body: "Collect images into named groups, tag the group, and open the whole set in your editor at once.",
      },
      {
        title: "Duplicates and sequences",
        body: "See files stored in more than one place, and find timelapses and bursts shot at a steady interval.",
      },
      {
        title: "On this day",
        body: "Revisit what you photographed on today's date in earlier years.",
      },
      {
        title: "Guided AI setup",
        body: "Review every model and runtime download before it starts. Each file is checked against a pinned size and SHA-256 hash.",
      },
      {
        title: "CPU or GPU",
        body: "Use CUDA on NVIDIA cards when it is available. CPU inference is always kept as a fallback.",
      },
      {
        title: "Storage you control",
        body: "Manage folders, keep records for disks that are offline, move Mochi's storage, and export the library database.",
      },
    ],
  },
  privacy: {
    eyebrow: "Privacy",
    title: "Your photos stay yours",
    lead: "Everything Mochi learns about your photos is computed and stored on your own machine.",
    points: [
      "Image analysis runs on your computer. Photos are never sent to a cloud service.",
      "Mochi never changes the bytes of your original files and never embeds metadata into them.",
      "Downloads of models and runtimes start only after you approve them.",
      "Mochi does not open Lightroom catalogs (.lrcat). Metadata exchange is designed around XMP sidecars.",
    ],
  },
  about: {
    eyebrow: "About",
    title: "A tool made by a photographer, for photographers",
    madeWith: "Made with love",
    madeWithBody:
      "Mochi is built in the open by a photographer who wanted a calmer way to find pictures in a RAW library that had outgrown its folder names. If you are curious about the photos behind it, they are on my site.",
    siteLink: "v1nceent.com",
    whyTitle: "Why Mochi?",
    whyBody:
      "Mochi is short for mochuelo, what we call the little owls of Venezuela: small, round-eyed birds that see clearly in the dark and miss nothing from their perch. Like a mochuelo, Mochi keeps a quiet watch over your photos and notices what is in each one, so you can find it again when you need it.",
    supportTitle: "Support Mochi",
    supportBody:
      "Mochi is free and open source under the GNU AGPL-3.0 license. If it saves you time, you can buy me a coffee on Ko-fi.",
    supportButton: "Support on Ko-fi",
  },
  download: {
    eyebrow: "Download",
    title: "Get Mochi",
    intro:
      "Mochi is in early development. Installers are published on GitHub Releases with a SHA-256 checksum next to each file.",
    button: "Download",
    buttonFor: (os) => `Download for ${os}`,
    yourSystem: "Your system",
    notAvailable: "Not available yet",
    preview: "preview",
    unreachable: "Could not reach GitHub to list installers. ",
    allBuilds: "All builds, release notes, and checksums are on",
    releasesLink: "GitHub Releases",
    unsigned:
      "Preview installers are not code-signed yet, so Windows SmartScreen may ask you to confirm. AI models and runtimes are downloaded later from Settings, after you review them.",
    requirements: {
      windows: "Windows 11 x64 · per-user install",
      macos: "Apple silicon and Intel",
      linux: "x64 AppImage · Ubuntu 22.04 or newer (glibc 2.35+)",
    },
  },
  footer: {
    license: "GNU AGPL v3.0",
    source: "Source code",
    docs: "Documentation",
    issues: "Report an issue",
    releases: "Releases",
    madeBy: "Made with ♥ by",
  },
};

const es: Content = {
  meta: {
    title: "Mochi — encuentra y organiza tus fotos RAW con IA local",
    description:
      "Complemento libre y de código abierto para tu biblioteca RAW y DNG. Busca, agrupa y describe fotos con IA que se ejecuta en tu computadora. Los originales nunca se mueven ni se modifican; abre tu selección en Lightroom Classic o LightCraft.",
  },
  nav: {
    howItWorks: "Cómo funciona",
    files: "Tus archivos",
    editors: "Editores",
    features: "Funciones",
    privacy: "Privacidad",
    about: "Acerca de",
    download: "Descargar",
    language: "Idioma",
  },
  hero: {
    title: "Encuentra y organiza tus fotos RAW con IA local",
    body: "Mochi indexa tu biblioteca RAW y DNG donde ya está guardada, crea vistas previas rápidas y describe cada foto con un modelo de visión que se ejecuta en tu propia computadora. Tus originales nunca se mueven, nunca se modifican y nunca salen de tu disco.",
    howItWorks: "Mira cómo funciona",
    tagline: "Libre y de código abierto · AGPL-3.0 · Versión preliminar para Windows 11",
  },
  screenshots: [
    {
      src: "screenshots/sequences.webp",
      alt: "Mochi mostrando secuencias detectadas de fotos de cielo nocturno y auroras",
      caption: "Secuencias: timelapses y ráfagas encontrados a partir de la hora de captura.",
      width: 1600,
      height: 1000,
    },
  ],
  how: {
    eyebrow: "Cómo funciona",
    title: "De una carpeta de archivos RAW a una biblioteca en la que puedes buscar",
    intro:
      "Mochi hace el trabajo lento en segundo plano, por lotes limitados, y continúa donde se quedó después de reiniciar.",
    steps: [
      {
        title: "Agrega tus carpetas",
        body: "Indica a Mochi las carpetas con tus archivos RAW, DNG y TIFF: discos internos, discos externos o ambos.",
        detail: "No se copia ni se mueve nada. Tus carpetas quedan organizadas tal como las dejaste.",
      },
      {
        title: "Una huella para cada archivo",
        body: "Cada archivo se procesa completo con BLAKE3. Las copias idénticas en distintas carpetas se vuelven una sola imagen con varias ubicaciones.",
        detail: "Los cambios de nombre y de lugar conservan su historial, y las copias duplicadas nunca se analizan dos veces.",
      },
      {
        title: "Vistas previas rápidas",
        body: "LibRaw decodifica tus archivos RAW en un proceso aparte y guarda vistas previas WebP compactas en la carpeta propia de Mochi.",
        detail: "Un archivo dañado puede detener ese proceso, nunca la aplicación. Tus originales solo se leen.",
      },
      {
        title: "Descripciones con IA local",
        body: "Un modelo de visión que corre en tu propio CPU o GPU NVIDIA escribe una descripción, etiquetas y categorías para las imágenes que elijas.",
        detail: "Tus ediciones quedan por encima de los resultados de la IA, así que volver a analizar nunca las sobrescribe.",
      },
      {
        title: "Busca, agrupa y envía",
        body: "Busca por palabras, fechas, cámara, lente y exposición. Arma grupos, revisa duplicados y secuencias, y abre tu selección en tu editor.",
        detail: "Lightroom Classic, LightCraft, Photoshop y PhotoCraft abren los originales donde están.",
      },
    ],
  },
  files: {
    eyebrow: "Tus archivos no se mueven",
    title: "Tus archivos RAW nunca cambian de lugar. Mochi guarda su trabajo en su propia carpeta.",
    intro:
      "Mochi es un complemento de la forma en que ya guardas tus fotos, no un lugar nuevo donde ponerlas. Lee tu biblioteca y escribe todo lo que aprende en otra parte.",
    libraryLabel: "Solo lectura",
    libraryTitle: "Tu biblioteca de fotos",
    libraryItems: ["D:\\Fotos\\2025\\Islandia\\", "  DSC_0412.NEF", "  DSC_0413.NEF", "  DSC_0413.xmp"],
    libraryNote: "Las mismas carpetas, los mismos nombres, los mismos bytes. Mochi solo los lee.",
    mochiLabel: "Creada por Mochi",
    mochiTitle: "Las carpetas de Mochi",
    mochiItems: [
      "Mochi\\",
      "  library.sqlite  índice de búsqueda",
      "  previews\\       vistas previas WebP",
      "  models\\         IA local, opcional",
    ],
    mochiNote:
      "Las vistas previas se pueden volver a crear en cualquier momento. Muévelas o vacíalas y tus fotos no se ven afectadas.",
    points: [
      {
        title: "Nada se mueve, copia ni renombra",
        body: "Tus archivos RAW se quedan en el disco y en la carpeta donde los guardaste. Conserva tu propia estructura de carpetas; Mochi la sigue.",
      },
      {
        title: "Ningún archivo RAW se modifica jamás",
        body: "Mochi nunca escribe dentro de archivos RAW, DNG, JPEG ni TIFF, ni les incrusta metadatos. Cada original conserva exactamente sus bytes.",
      },
      {
        title: "Una base de datos al lado, no adentro",
        body: "Descripciones, etiquetas, grupos y datos de captura viven en la base de datos SQLite de Mochi, así que la búsqueda es instantánea incluso con un disco desconectado.",
      },
      {
        title: "Un complemento, no un reemplazo",
        body: "Mochi te ayuda a encontrar y reunir fotos. La edición sigue en las herramientas que ya usas, abiertas sobre los mismos archivos originales.",
      },
    ],
  },
  editors: {
    eyebrow: "Funciona con tu editor",
    title: "Elige fotos en Mochi y edítalas donde siempre lo haces",
    intro:
      "Encuentra las tomas que quieres con la búsqueda, las secuencias y los grupos, y envía toda la selección a tu editor en un solo paso. Los editores abren los archivos originales en su lugar, así que nada se duplica y tus ediciones se quedan en tu editor.",
    list: [
      {
        name: "Lightroom Classic",
        how: "Colección, por referencia",
        body: "Un plug-in opcional de Mochi usa el SDK de Lightroom de Adobe para agregar los originales a una colección sin copiarlos. Mochi nunca abre tu catálogo .lrcat.",
      },
      {
        name: "LightCraft",
        how: "Álbum, agregado en su lugar",
        body: "Mochi abre LightCraft con una biblioteca aparte de Mochi y agrega el grupo como un álbum, así la biblioteca que usas normalmente queda tal como estaba.",
      },
      {
        name: "Photoshop y PhotoCraft",
        how: "Abrir imágenes seleccionadas",
        body: "Abre una imagen o una selección directo desde Mochi, a partir del archivo original en tu disco.",
      },
    ],
    note: "Mochi solo agrega fotos al editor; las ediciones que hagas allí no regresan a Mochi. Las integraciones con editores están en versión preliminar.",
  },
  tour: { eyebrow: "Recorrido", title: "Un vistazo de cerca" },
  features: {
    eyebrow: "Funciones",
    title: "Hecho para fotógrafos con bibliotecas grandes",
    list: [
      {
        title: "Una imagen, muchas copias",
        body: "Procesar el archivo completo encuentra fotos idénticas entre carpetas y discos, y reutiliza sus vistas previas y su análisis.",
      },
      {
        title: "Búsqueda que entiende fotos",
        body: "Búsqueda de texto en las descripciones y etiquetas de la IA, más filtros por fecha de captura, cámara, lente, apertura, velocidad, ISO y grupos.",
      },
      {
        title: "Grupos con etiquetas",
        body: "Reúne imágenes en grupos con nombre, etiqueta el grupo y abre todo el conjunto en tu editor a la vez.",
      },
      {
        title: "Duplicados y secuencias",
        body: "Ve los archivos guardados en más de un lugar y encuentra timelapses y ráfagas tomados a intervalos regulares.",
      },
      {
        title: "Un día como hoy",
        body: "Vuelve a ver lo que fotografiaste en esta misma fecha en años anteriores.",
      },
      {
        title: "Configuración guiada de IA",
        body: "Revisa cada descarga de modelo y motor antes de que empiece. Cada archivo se verifica contra un tamaño y un hash SHA-256 fijos.",
      },
      {
        title: "CPU o GPU",
        body: "Usa CUDA en tarjetas NVIDIA cuando esté disponible. El CPU siempre queda como respaldo.",
      },
      {
        title: "Almacenamiento bajo tu control",
        body: "Administra carpetas, conserva registros de discos desconectados, mueve el almacenamiento de Mochi y exporta la base de datos de la biblioteca.",
      },
    ],
  },
  privacy: {
    eyebrow: "Privacidad",
    title: "Tus fotos siguen siendo tuyas",
    lead: "Todo lo que Mochi aprende de tus fotos se calcula y se guarda en tu propia computadora.",
    points: [
      "El análisis de imágenes se hace en tu computadora. Las fotos nunca se envían a un servicio en la nube.",
      "Mochi nunca cambia los bytes de tus archivos originales ni les incrusta metadatos.",
      "Las descargas de modelos y motores empiezan solo después de que las apruebas.",
      "Mochi no abre catálogos de Lightroom (.lrcat). El intercambio de metadatos está pensado alrededor de archivos XMP.",
    ],
  },
  about: {
    eyebrow: "Acerca de",
    title: "Una herramienta hecha por un fotógrafo, para fotógrafos",
    madeWith: "Hecho con amor",
    madeWithBody:
      "Mochi se construye en abierto, hecho por un fotógrafo que quería una forma más tranquila de encontrar fotos en una biblioteca RAW que ya no cabía en nombres de carpetas. Si te da curiosidad ver las fotos detrás del proyecto, están en mi sitio.",
    siteLink: "v1nceent.com",
    whyTitle: "¿Por qué Mochi?",
    whyBody:
      "Mochi viene de mochuelo, como les decimos en Venezuela a las lechucitas: aves pequeñas, de ojos redondos, que ven claro en la oscuridad y no se les escapa nada desde su rama. Como un mochuelo, Mochi vigila tus fotos en silencio y se fija en lo que hay en cada una, para que la encuentres cuando la necesites.",
    supportTitle: "Apoya a Mochi",
    supportBody:
      "Mochi es libre y de código abierto bajo la licencia GNU AGPL-3.0. Si te ahorra tiempo, puedes invitarme un café en Ko-fi.",
    supportButton: "Apoyar en Ko-fi",
  },
  download: {
    eyebrow: "Descargar",
    title: "Obtén Mochi",
    intro:
      "Mochi está en desarrollo temprano. Los instaladores se publican en GitHub Releases con una suma SHA-256 junto a cada archivo.",
    button: "Descargar",
    buttonFor: (os) => `Descargar para ${os}`,
    yourSystem: "Tu sistema",
    notAvailable: "Aún no disponible",
    preview: "preliminar",
    unreachable: "No se pudo contactar a GitHub para listar los instaladores. ",
    allBuilds: "Todas las versiones, notas y sumas de verificación están en",
    releasesLink: "GitHub Releases",
    unsigned:
      "Los instaladores preliminares aún no están firmados, así que Windows SmartScreen puede pedirte que confirmes. Los modelos y motores de IA se descargan después desde Ajustes, una vez que los revisas.",
    requirements: {
      windows: "Windows 11 x64 · instalación por usuario",
      macos: "Apple silicon e Intel",
      linux: "AppImage x64 · Ubuntu 22.04 o posterior (glibc 2.35+)",
    },
  },
  footer: {
    license: "GNU AGPL v3.0",
    source: "Código fuente",
    docs: "Documentación",
    issues: "Reportar un problema",
    releases: "Versiones",
    madeBy: "Hecho con ♥ por",
  },
};

export const content: Record<Lang, Content> = { en, es };
