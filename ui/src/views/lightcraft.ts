import type { OpenedInLightcraftDto } from "../bindings/OpenedInLightcraftDto";
import { plural } from "../format";

/** What a LightCraft handoff did, and what it left out. */
export function openedInLightcraftMessage(opened: OpenedInLightcraftDto): string {
  const done = [
    opened.added > 0 && `added ${plural(opened.added, "image")}`,
    opened.alreadyThere > 0 && `${plural(opened.alreadyThere, "image")} already there`,
  ].filter((part): part is string => part !== false);
  const sent = (opened.cancelled ? "Stopped. " : "") + (done.length === 0
    ? "Nothing new was added to LightCraft."
    : `LightCraft album updated: ${done.join(", ")}.`);
  const left = [
    opened.failed > 0 && `${plural(opened.failed, "image")} LightCraft could not add`,
    opened.offline > 0 && `${plural(opened.offline, "image")} in disconnected folders`,
    opened.missing > 0 && `${plural(opened.missing, "image")} no longer on disk`,
    opened.unrepresentable > 0 && `${plural(opened.unrepresentable, "image")} LightCraft cannot open`,
  ].filter((part): part is string => part !== false);
  return left.length === 0 ? sent : `${sent} Left out: ${left.join(", ")}.`;
}
