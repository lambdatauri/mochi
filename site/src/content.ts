// Page copy lives here so it can be edited without touching layout code.
// Keep claims in line with README.md: do not list a platform as supported
// until its installer and end-to-end smoke tests pass (AGENTS.md).

export const REPO = "lambdatauri/mochi";
export const REPO_URL = `https://github.com/${REPO}`;
export const RELEASES_URL = `${REPO_URL}/releases`;

export interface Screenshot {
  /** Path under site/public/. */
  src: string;
  alt: string;
  caption: string;
  width: number;
  height: number;
}

/** The first entry is the hero image; the rest appear in the tour section. */
export const screenshots: Screenshot[] = [
  {
    src: "screenshots/sequences.webp",
    alt: "Mochi showing detected sequences of night-sky and aurora photos",
    caption: "Sequences: timelapses and bursts found from capture times.",
    width: 1600,
    height: 1000,
  },
];

export interface Step {
  title: string;
  body: string;
  detail: string;
}

export const steps: Step[] = [
  {
    title: "Add your folders",
    body: "Point Mochi at the folders that hold your RAW, DNG, and TIFF files: internal drives, external disks, or both.",
    detail: "Nothing is copied or moved. Mochi keeps its own index next to your library, not inside it.",
  },
  {
    title: "Fingerprint every file",
    body: "Each file is hashed in full with BLAKE3. Byte-identical copies in different folders become one image with several locations.",
    detail: "Renames and moves keep their history, and duplicate copies are never analyzed twice.",
  },
  {
    title: "Build fast previews",
    body: "LibRaw decodes your RAW files in a separate worker process and writes compact WebP previews and thumbnails.",
    detail: "A corrupt file can crash the worker, never the app. Your originals stay untouched.",
  },
  {
    title: "Describe with local AI",
    body: "A vision model running on your own CPU or NVIDIA GPU writes a description, tags, and categories for the images you choose.",
    detail: "Your edits sit on top of the AI's results, so re-running analysis never overwrites them.",
  },
  {
    title: "Search, group, and hand off",
    body: "Search by words, dates, camera, lens, and exposure. Build groups, review duplicates and sequences, then open your picks in your editor.",
    detail: "Lightroom Classic, LightCraft, Photoshop, and PhotoCraft open originals by reference.",
  },
];

export interface Feature {
  title: string;
  body: string;
}

export const features: Feature[] = [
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
];

export const privacyPoints: string[] = [
  "Image analysis runs on your computer. Photos are never sent to a cloud service.",
  "Mochi never changes the bytes of your original files and never embeds metadata into them.",
  "Downloads of models and runtimes start only after you approve them.",
  "Mochi does not open Lightroom catalogs (.lrcat). Metadata exchange is designed around XMP sidecars.",
];
