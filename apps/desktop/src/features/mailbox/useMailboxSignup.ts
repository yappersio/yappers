import { useEffect, useState } from "react";

import {
  getMailboxSettings,
  type MailboxSignupProgress,
} from "../../bridge/mailboxSettingsBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";

/** The active mailbox signup solve, refreshed by the start/end account invalidation. */
export function useMailboxSignup(): MailboxSignupProgress | null {
  const [signup, setSignup] = useState<MailboxSignupProgress | null>(null);
  useEffect(() => {
    let live = true;
    let request = 0;
    let stop: (() => void) | undefined;
    const load = () => {
      const current = ++request;
      void getMailboxSettings().then((settings) => {
        if (live && current === request) setSignup(settings.signup);
      }, () => undefined);
    };
    load();
    void listenForInvalidations(load).then((unlisten) => {
      if (live) stop = unlisten;
      else unlisten();
    }).catch(() => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, []);
  return signup;
}
