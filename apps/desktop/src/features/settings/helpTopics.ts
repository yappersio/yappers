// The Help page's topics and entries in catalog order, flattened for rendering (pure).

import type { MessageCatalog } from "../../i18n/types";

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

/** Every topic of `help`, each with its entries, in the catalog's order. */
export function helpTopics(help: MessageCatalog["help"]): readonly HelpTopic[] {
  return Object.entries(help.topics).map(([topicId, topic]) => ({
    id: topicId,
    title: topic.title,
    entries: Object.entries(topic.entries).map(([entryId, entry]) => ({
      id: `${topicId}.${entryId}`,
      q: entry.q,
      a: entry.a,
    })),
  }));
}
