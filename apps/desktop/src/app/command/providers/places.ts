import type { CommandProvider } from "../types";
import { boundedStable, textParts } from "./shared";

const places = [
  ["home", "home"],
  ["people", "people"],
  ["messages", "messages"],
  ["devices", "devices"],
  ["activity", "activity"],
  ["settings", "settings"],
] as const;

export const placesProvider: CommandProvider = {
  id: "places",
  maxResults: places.length,
  collect(context, copy) {
    if (context.mode !== "ready") return [];
    return boundedStable(
      places.map(([id, route]) => ({
        id: `place:${id}`,
        group: "places",
        ...textParts(copy.places[id]),
        icon:
          id === "home"
            ? "home"
            : id === "people"
              ? "people"
              : id === "messages"
                ? "message"
                : id === "devices"
                  ? "device"
                  : id,
        intent: {
          kind: "navigate",
          route:
            route === "settings"
              ? { kind: "settings", section: null }
              : { kind: route },
        },
        sourceRevision: context.sourceRevision,
        safeRecentDestination: true,
      })),
      places.length,
    );
  },
};
