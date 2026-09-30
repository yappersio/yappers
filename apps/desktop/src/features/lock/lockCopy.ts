// The wording of the current language, for the lock code that tells the person something without
// being a component (the lock action's failure notice). The lock owner hands over the catalog
// whenever the language changes; until it does, and in tests, the English catalog stands.

import { enCatalog } from "../../i18n/catalogs/en";
import type { MessageCatalog } from "../../i18n/types";

let current: MessageCatalog["lock"] = enCatalog.lock;

export function setLockCopy(copy: MessageCatalog["lock"]): void {
  current = copy;
}

export function lockCopy(): MessageCatalog["lock"] {
  return current;
}
