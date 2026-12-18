import { useMemo } from "react";
import type { McpTarget } from "../../bridge/localBotMcpBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { chipLabel, indexDirectory, type ScopeDirectory } from "./scopeModel";

/** The chip text of a scope target, in the current language. */
export function useChipLabel(directory: ScopeDirectory): (target: McpTarget) => string {
  const text = useI18n().messages.bots.ai;
  const index = useMemo(() => indexDirectory(directory), [directory]);
  return (target) => chipLabel(target, index, {
    allSpaces: text.chipAllSpaces,
    allDms: text.chipAllDms,
    owner: text.chipOwner,
    dmWith: text.chipDm,
    channelIn: text.chipChannel,
    roleIn: text.chipRole,
  });
}
