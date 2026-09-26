import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

import { scopedModerationRequest } from "./ScopedModerationDialog";
import type { ScopedModerationTarget } from "./scopedModerationActions";

const MEMBER_ACCOUNT_ID = "b".repeat(64);
const NAME = "Aiko Tanaka";

function request(target: ScopedModerationTarget) {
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

  it("makes a ban wait for the member's name typed exactly", () => {
    const ban = request({ kind: "ban", accountId: MEMBER_ACCOUNT_ID });
    expect(ban.title).toBe(`Ban ${NAME}?`);
    expect(ban.description).toContain("until they're unbanned");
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
    expect(appoint.description).toContain("Admins hold every permission in this Space.");
    expect(appoint.tone).toBe("neutral");
  });

  it("removes an Admin as a danger confirmation naming them", () => {
    const remove = request({ kind: "removeAdmin", accountId: MEMBER_ACCOUNT_ID });
    expect(remove.title).toBe(`Remove ${NAME} as an Admin?`);
    expect(remove.confirmLabel).toBe("Remove Admin");
    expect(remove.tone).toBe("danger");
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
