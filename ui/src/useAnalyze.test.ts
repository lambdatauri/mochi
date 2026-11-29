import { describe, expect, it } from "vitest";

import type { AnalysisRequestDto } from "./bindings/AnalysisRequestDto";
import { applyLanguage } from "./i18n";
import { analysisMessage } from "./useAnalyze";

const none: AnalysisRequestDto = {
  queued: 0, alreadyAnalyzed: 0, alreadyQueued: 0, sceneQueued: 0, sceneAlready: 0, animalQueued: 0,
};

describe("analysisMessage", () => {
  it("keeps the AI model's wording when only it ran", () => {
    expect(analysisMessage({ ...none, queued: 3, alreadyAnalyzed: 1 }))
      .toBe("Queued 3 images for analysis (1 image already analyzed).");
  });

  it("names scene tags when only the scene pack ran", () => {
    expect(analysisMessage({ ...none, sceneQueued: 5 })).toBe("Queued 5 images for scene tags.");
  });

  it("names both packs", () => {
    expect(analysisMessage({ ...none, queued: 2, sceneQueued: 4, sceneAlready: 1 }))
      .toBe("Queued 2 images for descriptions and 4 for scene tags (1 image already done or queued for scene tags).");
  });

  it("names all three", () => {
    expect(analysisMessage({ ...none, queued: 1, sceneQueued: 2, animalQueued: 3 }))
      .toBe("Queued 1 image for descriptions, 2 for scene tags, and 3 for animal names.");
  });

  it("says when nothing was new", () => {
    expect(analysisMessage({ ...none, sceneAlready: 2 }))
      .toBe("Nothing new to analyze (2 images already done or queued for scene tags).");
    expect(analysisMessage(none)).toBe("Nothing new to analyze (no images).");
  });
});

it("uses Spanish agreement for image counts", () => {
  applyLanguage("es");
  expect(analysisMessage({ ...none, queued: 1, alreadyAnalyzed: 3 }))
    .toBe("En cola: 1 imagen para analizar (3 imágenes ya analizadas).");
});
