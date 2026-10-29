import { enCatalog } from "./catalogs/en";
import type { MessageCatalog } from "./types";

let current: MessageCatalog = enCatalog;

export function setCallMessages(messages: MessageCatalog): void {
  current = messages;
}

export function callMessages(): MessageCatalog {
  return current;
}
