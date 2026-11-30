import { useEffect, useState } from "react";

import {
  getMailboxSettings,
  type MailboxSignupProgress,
} from "../../bridge/mailboxSettingsBridge";
import {
  listenForInvalidations,
  type AppInvalidatedEvent,
} from "../../bridge/stateEvents";

/** Whether an invalidation can change the account's mailbox signup status. */
export function mailboxSignupInvalidated(event: AppInvalidatedEvent): boolean {
  return event.full || event.scopes.some((scope) => scope.kind === "account");
}

export interface MailboxSignupRefresh {
  invalidate(event: AppInvalidatedEvent): void;
  stop(): void;
}

/**
 * Reads the mailbox signup status once, then once per account invalidation.
 * One read is in flight and one other is queued, so a burst of events cannot
 * multiply the reads.
 */
export function createMailboxSignupRefresh(
  load: () => Promise<void>,
): MailboxSignupRefresh {
  let live = true;
  let running = false;
  let again = false;
  const run = () => {
    try {
      return load();
    } catch {
      return Promise.resolve();
    }
  };
  const refresh = () => {
    if (!live) return;
    if (running) { again = true; return; }
    running = true;
    void run().catch(() => undefined).finally(() => {
      running = false;
      if (again) {
        again = false;
        refresh();
      }
    });
  };
  refresh();
  return {
    invalidate(event) {
      if (mailboxSignupInvalidated(event)) refresh();
    },
    stop() { live = false; },
  };
}

/** The active mailbox signup solve, refreshed by account invalidations. */
export function useMailboxSignup(): MailboxSignupProgress | null {
  const [signup, setSignup] = useState<MailboxSignupProgress | null>(null);
  useEffect(() => {
    let live = true;
    let request = 0;
    let stop: (() => void) | undefined;
    const refresh = createMailboxSignupRefresh(() => {
      const current = ++request;
      return getMailboxSettings().then((settings) => {
        if (live && current === request) setSignup(settings.signup);
      }, () => undefined);
    });
    void listenForInvalidations(refresh.invalidate).then((unlisten) => {
      if (live) stop = unlisten;
      else unlisten();
    }).catch(() => undefined);
    return () => {
      live = false;
      refresh.stop();
      stop?.();
    };
  }, []);
  return signup;
}
