import { useEffect, useState } from "react";

import { localBotMcpDirectory } from "../../bridge/localBotMcpBridge";
import type { ScopeDirectory } from "./scopeModel";

const EMPTY: ScopeDirectory = { spaces: [], people: [] };

/**
 * The bot's own Spaces (with their channels and roles) and friends, for naming and choosing the
 * targets of the bot's permissions. Empty until the bot answers, and when it cannot.
 */
export function useBotDirectory(name: string): ScopeDirectory {
  const [directory, setDirectory] = useState<ScopeDirectory>(EMPTY);
  useEffect(() => {
    let live = true;
    localBotMcpDirectory(name)
      .then((found) => { if (live) setDirectory(found); })
      .catch(() => undefined);
    return () => { live = false; };
  }, [name]);
  return directory;
}
