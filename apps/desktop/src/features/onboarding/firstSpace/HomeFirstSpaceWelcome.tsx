// Home's first-run host (decision 2026-11-27): once, after onboarding, when the
// account has no Space, it opens "Create your first Space". The close, the
// join link and the Discord row all dismiss the automatic offer for good; the
// dock still opens the same window on demand. The welcome and its two exits
// are the only things this host renders.

import { useEffect, useRef, useState } from "react";

import { useHandoffComplete } from "../../../app/shell/HandoffCompleteContext";
import { DiscordTemplateImportDialog } from "../../scopedSpaces/DiscordTemplateImportDialog";
import { ScopedJoinWithLinkDialog } from "../../scopedSpaces/ScopedJoinWithLinkDialog";
import { ImportSpaceTemplateDialog } from "../../spaceTemplates/ImportSpaceTemplateDialog";

import { FirstSpaceDialog } from "./FirstSpaceDialog";
import { useFirstRunFacts } from "./useFirstRun";
import { useFirstRunPreferences } from "./firstRunPreferences";

export function HomeFirstSpaceWelcome({ accountId }: { accountId: string }) {
  const handoffComplete = useHandoffComplete();
  const facts = useFirstRunFacts(accountId);
  const dismissed = useFirstRunPreferences((state) => state.preferences.welcomeDismissed);
  const dismissWelcome = useFirstRunPreferences((state) => state.dismissWelcome);
  const [open, setOpen] = useState(false);
  const [joinOpen, setJoinOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [templateOpen, setTemplateOpen] = useState(false);
  const offered = useRef(false);

  useEffect(() => {
    if (!handoffComplete || !facts.listReady) return;
    // A Space (or a friend who shared one) settles the offer for good.
    if (facts.spaceCount > 0) {
      if (!dismissed) dismissWelcome();
      return;
    }
    if (dismissed || offered.current) return;
    offered.current = true;
    dismissWelcome();
    setOpen(true);
  }, [dismissed, dismissWelcome, facts.listReady, facts.spaceCount, handoffComplete]);

  function closeWelcome() {
    setOpen(false);
  }

  return (
    <>
      <FirstSpaceDialog
        accountId={accountId}
        open={open}
        firstRun
        onClose={closeWelcome}
        onJoin={() => {
          dismissWelcome();
          closeWelcome();
          setJoinOpen(true);
        }}
        onImportTemplate={() => {
          dismissWelcome();
          closeWelcome();
          setTemplateOpen(true);
        }}
        onImportDiscord={() => {
          dismissWelcome();
          closeWelcome();
          setImportOpen(true);
        }}
      />
      <ScopedJoinWithLinkDialog
        accountId={accountId}
        open={joinOpen}
        prefill=""
        onClose={() => setJoinOpen(false)}
      />
      <DiscordTemplateImportDialog
        accountId={accountId}
        open={importOpen}
        onClose={() => setImportOpen(false)}
      />
      <ImportSpaceTemplateDialog
        accountId={accountId}
        open={templateOpen}
        onClose={() => setTemplateOpen(false)}
      />
    </>
  );
}
