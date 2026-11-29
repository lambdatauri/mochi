import { expect, it } from "vitest";

import { applyLanguage } from "../i18n";
import { openedInLightcraftMessage } from "./lightcraft";

const nothingLeftOut = {
  failed: 0, offline: 0, missing: 0, unrepresentable: 0, lightcraftStarted: true, cancelled: false,
};

it("says what LightCraft added and what was left out", () => {
  expect(openedInLightcraftMessage({ ...nothingLeftOut, added: 3, alreadyThere: 0 }))
    .toBe("LightCraft album updated: added 3 images.");
  expect(openedInLightcraftMessage({ ...nothingLeftOut, added: 1, alreadyThere: 2, failed: 1, offline: 2 }))
    .toBe("LightCraft album updated: added 1 image, 2 images already there. "
      + "Left out: 1 image LightCraft could not add, 2 images in disconnected folders.");
  expect(openedInLightcraftMessage({ ...nothingLeftOut, added: 0, alreadyThere: 0, missing: 1 }))
    .toBe("Nothing new was added to LightCraft. Left out: 1 image no longer on disk.");
  expect(openedInLightcraftMessage({ ...nothingLeftOut, added: 5, alreadyThere: 0, cancelled: true }))
    .toBe("Stopped. LightCraft album updated: added 5 images.");
});

it("reports the handoff result in Spanish", () => {
  applyLanguage("es");
  expect(openedInLightcraftMessage({ ...nothingLeftOut, added: 3, alreadyThere: 0 }))
    .toBe("Álbum de LightCraft actualizado: se agregaron 3 imágenes.");
});
