import { applyLanguage } from "./i18n";
import { libraryImportedMessage } from "./LibraryImportNotice";

const imported = { failed: false, folders: 2, otherSystem: true, unconvertiblePaths: 0, missingPreviews: 0 };

it("tells what to do after an import from another system", () => {
  expect(libraryImportedMessage(imported)).toBe(
    "Library imported. Use Locate folder… in Folders for each of its 2 folders; unchanged files are not read again.");
  expect(libraryImportedMessage({ ...imported, otherSystem: false, missingPreviews: 5, unconvertiblePaths: 1 })).toBe(
    "Library imported. Use Quick rescan in Folders to find changes without reading unchanged files again."
    + " Previews for 5 images are made again as folders are scanned."
    + " 1 file cannot be named on this system and will show as missing.");
  expect(libraryImportedMessage({ ...imported, failed: true })).toBe(
    "The library could not be imported. Your previous library is still in use.");
});

it("explains a library import in Spanish", () => {
  applyLanguage("es");
  expect(libraryImportedMessage({ ...imported, missingPreviews: 2 })).toContain(
    "Las vistas previas de 2 imágenes se regeneran al escanear las carpetas.");
});
