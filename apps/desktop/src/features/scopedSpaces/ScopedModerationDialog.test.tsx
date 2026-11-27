import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { spaceCallLine } from "../calls/callImpact";

import { scopedModerationErrorMessage, scopedModerationRequest } from "./ScopedModerationDialog";
import type { ScopedModerationTarget } from "./scopedModerationActions";

const MEMBER_ACCOUNT_ID = "b".repeat(64);
const NAME = "Aiko Tanaka";

function request(target: Exclude<ScopedModerationTarget, { kind: "removeTimeout" }>) {
  return scopedModerationRequest(target, NAME, enCatalog.scopedSpaces, enCatalog.spaceAdmin, async () => ({
    ok: true,
  }));
}

describe("scopedModerationRequest", () => {
  it("names the member a kick would remove, as a danger confirmation that runs the action", async () => {
    const kick = request({ kind: "kick", accountId: MEMBER_ACCOUNT_ID });
    expect(kick.title).toBe(`Remove ${NAME} from this Space?`);
    expect(kick.confirmLabel).toBe("Remove from Space");
    expect(kick.tone).toBe("danger");
    expect(kick.typeToConfirm).toBeUndefined();
    await expect(kick.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
  });

  it("asks how long for a timeout, as a neutral confirmation, and says why a gone member closes it", () => {
    const timeout = request({ kind: "timeout", accountId: MEMBER_ACCOUNT_ID });
    expect(timeout.title).toBe(`Time out ${NAME}?`);
    expect(timeout.confirmLabel).toBe("Timeout");
    expect(timeout.tone).toBe("neutral");
    expect(timeout.typeToConfirm).toBeUndefined();
  });

  it("makes a ban wait for the member's name typed exactly", () => {
    const ban = request({ kind: "ban", accountId: MEMBER_ACCOUNT_ID });
    expect(ban.title).toBe(`Ban ${NAME}?`);
    expect(ban.description).toContain("until unbanned");
    expect(ban.typeToConfirm).toEqual({ expected: NAME, prompt: `Type ${NAME} to ban them.` });
  });

  it("asks the reader to confirm its own leave without naming anyone", () => {
    const leave = request({ kind: "leave" });
    expect(leave.title).toBe("Leave this Space?");
    expect(leave.confirmLabel).toBe("Leave Space");
    expect(leave.title).not.toContain(NAME);
  });

  // ADR 0055 plan slice S36b: the owner's Admin appointment and removal.
  it("makes someone an Admin as a neutral confirmation naming them", () => {
    const appoint = request({ kind: "appointAdmin", accountId: MEMBER_ACCOUNT_ID });
    expect(appoint.title).toBe(`Make ${NAME} an Admin?`);
    expect(appoint.description).toContain("Admins have every permission.");
    expect(appoint.tone).toBe("neutral");
  });

  it("removes an Admin as a danger confirmation naming them", () => {
    const remove = request({ kind: "removeAdmin", accountId: MEMBER_ACCOUNT_ID });
    expect(remove.title).toBe(`Remove ${NAME} as an Admin?`);
    expect(remove.confirmLabel).toBe("Remove Admin");
    expect(remove.tone).toBe("danger");
  });

  it("says the call ends with a leave from a Space whose voice channel the reader is in", () => {
    const plain = request({ kind: "leave" });
    expect(plain.description).toBe(
      "You lose access to its channels. Only a new invite lets you join again.",
    );
    const call = { spaceId: "a".repeat(64), channelId: "c".repeat(64), channel: "Lounge", sharing: false };
    const inCall = scopedModerationRequest(
      { kind: "leave" },
      NAME,
      enCatalog.scopedSpaces,
      enCatalog.spaceAdmin,
      async () => ({ ok: true }),
      { callLines: [spaceCallLine(enCatalog.calls, call)] },
    );
    expect(inCall.description).toBe(`${plain.description} This ends your call in Lounge.`);
    const sharing = scopedModerationRequest(
      { kind: "leave" },
      NAME,
      trCatalog.scopedSpaces,
      trCatalog.spaceAdmin,
      async () => ({ ok: true }),
      { callLines: [spaceCallLine(trCatalog.calls, { ...call, sharing: true })] },
    );
    expect(sharing.description).toContain("Lounge kanalındaki araman biter ve yayının durur.");
  });

  it("adds nothing about a call to what a kick or a ban says", () => {
    const kick = scopedModerationRequest(
      { kind: "kick", accountId: MEMBER_ACCOUNT_ID },
      NAME,
      enCatalog.scopedSpaces,
      enCatalog.spaceAdmin,
      async () => ({ ok: true }),
    );
    expect(kick.description).toBe(enCatalog.scopedSpaces.removeMemberDetail);
  });

  it("closes a question about a member who left meanwhile, with a word for why", () => {
    let listed = true;
    const ask = (target: Exclude<ScopedModerationTarget, { kind: "removeTimeout" }>) =>
      scopedModerationRequest(
        target,
        NAME,
        enCatalog.scopedSpaces,
        enCatalog.spaceAdmin,
        async () => ({ ok: true }),
        { isCurrent: () => listed },
      );
    for (const kind of ["kick", "appointAdmin", "removeAdmin"] as const) {
      const built = ask({ kind, accountId: MEMBER_ACCOUNT_ID });
      expect(built.target?.key).toBe(`moderation:${kind}:${MEMBER_ACCOUNT_ID}`);
      expect(built.target?.invalidatedMessage).toBe(`${NAME} is no longer in this Space.`);
      listed = true;
      expect(built.target?.isCurrent()).toBe(true);
      listed = false;
      expect(built.target?.isCurrent()).toBe(false);
    }
  });

  it("closes a question about leaving a Space the reader already left", () => {
    const built = scopedModerationRequest(
      { kind: "leave" },
      NAME,
      enCatalog.scopedSpaces,
      enCatalog.spaceAdmin,
      async () => ({ ok: true }),
      { isCurrent: () => false },
    );
    expect(built.target?.isCurrent()).toBe(false);
    expect(built.target?.invalidatedMessage).toBe("You are not in this Space any more.");
  });

  it("never closes a ban for a member who is gone, since a ban needs no member", () => {
    const built = scopedModerationRequest(
      { kind: "ban", accountId: MEMBER_ACCOUNT_ID },
      NAME,
      enCatalog.scopedSpaces,
      enCatalog.spaceAdmin,
      async () => ({ ok: true }),
      { isCurrent: () => false },
    );
    expect(built.target).toBeUndefined();
  });

  it("asks without a stale guard where the caller gives none", () => {
    expect(request({ kind: "kick", accountId: MEMBER_ACCOUNT_ID }).target).toBeUndefined();
  });

  it("says the same in Turkish", () => {
    const built = scopedModerationRequest(
      { kind: "kick", accountId: MEMBER_ACCOUNT_ID },
      NAME,
      trCatalog.scopedSpaces,
      trCatalog.spaceAdmin,
      async () => ({ ok: true }),
      { isCurrent: () => false },
    );
    expect(built.target?.invalidatedMessage).toBe(`${NAME} artık bu Space'te değil.`);
  });

  it("hands the action's typed refusal to the dialog's feedback line", async () => {
    const refused = scopedModerationRequest(
      { kind: "kick", accountId: MEMBER_ACCOUNT_ID },
      NAME,
      enCatalog.scopedSpaces,
      enCatalog.spaceAdmin,
      async () => ({ ok: false, message: "The Space rejected this action." }),
    );
    await expect(refused.action?.(new AbortController().signal)).resolves.toEqual({
      ok: false,
      message: "The Space rejected this action.",
    });
  });
});

describe("scopedModerationErrorMessage", () => {
  const text = enCatalog.scopedSpaces;
  const member = "f".repeat(64);

  it("says a member who left meanwhile is no longer a member, in both languages (R5-C-01)", () => {
    for (const kind of ["kick", "appointAdmin", "removeAdmin"] as const) {
      expect(scopedModerationErrorMessage({ kind, accountId: member }, "scoped_not_member", "Mert", text)).toBe(
        "Mert is no longer a member of this Space.",
      );
    }
    expect(
      scopedModerationErrorMessage({ kind: "kick", accountId: member }, "scoped_not_member", "Mert", trCatalog.scopedSpaces),
    ).toBe("Mert artık bu Space'in üyesi değil.");
  });

  it("keeps every other refusal, and a leave's, as the common copy says it", () => {
    expect(scopedModerationErrorMessage({ kind: "leave" }, "scoped_not_member", "Mert", text)).toBe(
      text.errorMessage("scoped_not_member"),
    );
    expect(scopedModerationErrorMessage({ kind: "kick", accountId: member }, "scoped_rejected", "Mert", text)).toBe(
      text.errorMessage("scoped_rejected"),
    );
  });
});
