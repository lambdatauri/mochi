import type { OpenedInLightcraftDto } from "../bindings/OpenedInLightcraftDto";
import { plural } from "../format";
import { activeLanguage, defineMessages } from "../i18n";

const messages = defineMessages({
  en: {
    stopped: "Stopped. ",
    nothingAdded: "Nothing new was added to LightCraft.",
    added: (n: number) => `added ${plural(n, "image")}`,
    alreadyThere: (n: number) => `${plural(n, "image")} already there`,
    updated: (details: string) => `LightCraft album updated: ${details}.`,
    failed: (n: number) => `${plural(n, "image")} LightCraft could not add`,
    offline: (n: number) => `${plural(n, "image")} in disconnected folders`,
    missing: (n: number) => `${plural(n, "image")} no longer on disk`,
    unrepresentable: (n: number) => `${plural(n, "image")} LightCraft cannot open`,
    leftOut: (sent: string, details: string) => `${sent} Left out: ${details}.`,
  },
  es: {
    stopped: "Envío detenido. ",
    nothingAdded: "No se agregaron imágenes nuevas a LightCraft.",
    added: (n: number) => `${n === 1 ? "se agregó" : "se agregaron"} ${plural(n, "imagen", "imágenes")}`,
    alreadyThere: (n: number) =>
      `${plural(n, "imagen", "imágenes")} que ya ${n === 1 ? "estaba" : "estaban"} en el álbum`,
    updated: (details: string) => `Álbum de LightCraft actualizado: ${details}.`,
    failed: (n: number) => `${plural(n, "imagen", "imágenes")} que LightCraft no pudo agregar`,
    offline: (n: number) => `${plural(n, "imagen", "imágenes")} en carpetas desconectadas`,
    missing: (n: number) =>
      `${plural(n, "imagen", "imágenes")} que ya no ${n === 1 ? "está" : "están"} en el disco`,
    unrepresentable: (n: number) => `${plural(n, "imagen", "imágenes")} que LightCraft no puede abrir`,
    leftOut: (sent: string, details: string) => `${sent} Fuera del envío: ${details}.`,
  },
});

/** What a LightCraft handoff did, and what it left out. */
export function openedInLightcraftMessage(opened: OpenedInLightcraftDto): string {
  const t = messages[activeLanguage()];
  const done = [
    opened.added > 0 && t.added(opened.added),
    opened.alreadyThere > 0 && t.alreadyThere(opened.alreadyThere),
  ].filter((part): part is string => part !== false);
  const sent = (opened.cancelled ? t.stopped : "") + (done.length === 0
    ? t.nothingAdded
    : t.updated(done.join(", ")));
  const left = [
    opened.failed > 0 && t.failed(opened.failed),
    opened.offline > 0 && t.offline(opened.offline),
    opened.missing > 0 && t.missing(opened.missing),
    opened.unrepresentable > 0 && t.unrepresentable(opened.unrepresentable),
  ].filter((part): part is string => part !== false);
  return left.length === 0 ? sent : t.leftOut(sent, left.join(", "));
}
