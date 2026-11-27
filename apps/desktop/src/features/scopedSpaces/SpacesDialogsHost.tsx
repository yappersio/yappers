import { useCallback, useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router";

import {
  clearScopedJoinLinkPrefill,
  readScopedJoinLinkHistory,
  useScopedJoinLinkPrefill,
} from "../../app/open-intents/scopedJoinLinkPrefill";
import { readSpaceIntent, type SpaceIntent } from "../../app/shell/spaceIntents";
import { productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";

import { DiscordTemplateImportDialog } from "./DiscordTemplateImportDialog";
import { ScopedCreateSpaceDialog } from "./ScopedCreateSpaceDialog";
import { ScopedJoinWithLinkDialog } from "./ScopedJoinWithLinkDialog";

export interface SpacesDialogs {
  open: SpaceIntent | null;
  /** The link the join dialog starts from. */
  prefill: string;
  /** The history window a direct-message invitation card chose for it, else `null`. */
  prefillHistory: ScopedJoinHistoryChoice | null;
  show(dialog: SpaceIntent): void;
  close(): void;
}

/**
 * The Spaces route's create and join dialogs (design-system 9.5, 10.7):
 * the switcher's create and join items arrive as a typed location-state
 * intent (P2A's `spaceIntents.ts`), consumed once -- the entry's state is
 * replaced without it, so Back or a reload never reopens the dialog -- and
 * a link prefilled by a deep link or a direct-message card opens the join
 * dialog with it (read once, then cleared).
 */
export function useSpacesDialogs(accountId: string): SpacesDialogs {
  const location = useLocation();
  const navigate = useNavigate();
  const [open, setOpen] = useState<SpaceIntent | null>(null);
  const [prefill, setPrefill] = useState("");
  const [prefillHistory, setPrefillHistory] = useState<ScopedJoinHistoryChoice | null>(null);
  const pendingLink = useScopedJoinLinkPrefill(accountId);
  const intent = readSpaceIntent(location.state);

  useEffect(() => {
    if (intent === null) return;
    setPrefill("");
    setPrefillHistory(null);
    setOpen(intent);
    void navigate(`${location.pathname}${location.search}`, { replace: true, state: productLocationState(accountId) });
  }, [accountId, intent, location.pathname, location.search, navigate]);

  useEffect(() => {
    if (pendingLink === "") return;
    setPrefill(pendingLink);
    setPrefillHistory(readScopedJoinLinkHistory(accountId));
    setOpen("join");
    clearScopedJoinLinkPrefill(accountId);
  }, [accountId, pendingLink]);

  const show = useCallback((dialog: SpaceIntent) => {
    setPrefill("");
    setPrefillHistory(null);
    setOpen(dialog);
  }, []);
  const close = useCallback(() => setOpen(null), []);
  return { open, prefill, prefillHistory, show, close };
}

/**
 * Renders the dialogs `useSpacesDialogs` drives, and Import from a Discord
 * template, which Create Space hands over to.
 */
export function SpacesDialogsHost({ accountId, dialogs }: { accountId: string; dialogs: SpacesDialogs }) {
  const [importOpen, setImportOpen] = useState(false);
  return (
    <>
      <ScopedCreateSpaceDialog
        accountId={accountId}
        open={dialogs.open === "create"}
        onClose={dialogs.close}
        onImportDiscord={() => {
          dialogs.close();
          setImportOpen(true);
        }}
      />
      <DiscordTemplateImportDialog
        accountId={accountId}
        open={importOpen}
        onClose={() => setImportOpen(false)}
      />
      <ScopedJoinWithLinkDialog
        accountId={accountId}
        open={dialogs.open === "join"}
        prefill={dialogs.prefill}
        prefillHistory={dialogs.prefillHistory}
        onClose={dialogs.close}
      />
    </>
  );
}
