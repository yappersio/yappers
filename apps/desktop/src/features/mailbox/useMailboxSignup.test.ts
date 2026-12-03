import { describe, expect, it } from "vitest";

import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import {
  createMailboxSignupRefresh,
  mailboxSignupInvalidated,
} from "./useMailboxSignup";

function invalidated(
  scopes: AppInvalidatedEvent["scopes"],
  full = false,
): AppInvalidatedEvent {
  return {
    revision: 1,
    accountId: "a".repeat(64),
    sessionId: 1,
    full,
    fullCause: full ? "lag" : null,
    scopes,
  };
}

const MESSAGE = { kind: "conversation", peerAccountId: "b".repeat(64) } as const;
const PRESENCE = { kind: "spacePresence", spaceId: "c".repeat(64) } as const;
const ACCOUNT = { kind: "account" } as const;

async function settle(): Promise<void> {
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
}

describe("mailbox signup invalidations", () => {
  it("ignores message and presence scopes but accepts account and full events", () => {
    expect(mailboxSignupInvalidated(invalidated([MESSAGE, PRESENCE]))).toBe(false);
    expect(mailboxSignupInvalidated(invalidated([ACCOUNT]))).toBe(true);
    expect(mailboxSignupInvalidated(invalidated([MESSAGE], true))).toBe(true);
  });

  it("reads nothing for a burst of message/presence invalidations", async () => {
    let reads = 0;
    const pending: Array<() => void> = [];
    const refresh = createMailboxSignupRefresh(() => {
      reads += 1;
      return new Promise<void>((resolve) => pending.push(resolve));
    });
    expect(reads).toBe(1);
    pending.shift()?.();
    await settle();

    for (let index = 0; index < 100; index += 1) {
      refresh.invalidate(invalidated(index % 2 === 0 ? [MESSAGE] : [PRESENCE]));
    }
    expect(reads).toBe(1);
    refresh.stop();
  });

  it("coalesces an account burst into one in-flight read and one queued read", async () => {
    let reads = 0;
    const pending: Array<() => void> = [];
    const refresh = createMailboxSignupRefresh(() => {
      reads += 1;
      return new Promise<void>((resolve) => pending.push(resolve));
    });
    expect(reads).toBe(1);
    pending.shift()?.();
    await settle();

    for (let index = 0; index < 100; index += 1) {
      refresh.invalidate(invalidated([ACCOUNT]));
    }
    expect(reads).toBe(2);

    for (let index = 0; index < 100; index += 1) {
      refresh.invalidate(invalidated([ACCOUNT]));
    }
    expect(reads).toBe(2);

    pending.shift()?.();
    await settle();
    expect(reads).toBe(3);
    pending.shift()?.();
    await settle();
    refresh.stop();
  });
});
