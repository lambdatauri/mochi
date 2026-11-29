import "@testing-library/jest-dom/vitest";
import { afterEach } from "vitest";

import { applyLanguage } from "./i18n";

// The language is module state; keep one test's choice from leaking into the next.
afterEach(() => {
  applyLanguage("system");
});
