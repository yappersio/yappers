// The Help page's topics and entries in catalog order, flattened for rendering (pure).

import type { MessageCatalog } from "../../i18n/types";
import { GIPHY_ENABLED } from "../expressions/giphyConfig";

/** Entries this build hides: the GIPHY answer while GIPHY is hidden. */
function hiddenEntries(giphyEnabled: boolean): ReadonlySet<string> {
  return new Set(giphyEnabled ? [] : ["media.gifs"]);
}

export interface HelpEntry {
  /** Unique across the page: `<topic>.<entry>`. */
  id: string;
  q: string;
  a: string;
}

export interface HelpTopic {
  id: string;
  title: string;
  entries: readonly HelpEntry[];
}

/** Every topic of `help`, each with its shown entries, in the catalog's order. */
export function helpTopics(
  help: MessageCatalog["help"],
  giphyEnabled = GIPHY_ENABLED,
): readonly HelpTopic[] {
  const hidden = hiddenEntries(giphyEnabled);
  return Object.entries(help.topics).map(([topicId, topic]) => ({
    id: topicId,
    title: topic.title,
    entries: Object.entries(topic.entries)
      .map(([entryId, entry]) => ({
        id: `${topicId}.${entryId}`,
        q: entry.q,
        a: entry.a,
      }))
      .filter((entry) => !hidden.has(entry.id)),
  }));
}
