import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { Locale } from "../../i18n/types";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import {
  attemptScopedJoin,
  JOIN_DIALOG_START,
  JOIN_NOTE_MAX_CHARS,
  joinNoteFits,
  joinNoteLength,
  joinNoteToSend,
  joinDialogReducer,
  ScopedJoinDialogView,
  type JoinDialogAction,
  type JoinDialogState,
} from "./ScopedJoinWithLinkDialog";
import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("./scopedMemberActions", () => ({ redeemScopedLinkAction: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const CODE = "7K2P9-QXMAB";
const TEXT = enCatalog.scopedSpaces;
const redeem = vi.mocked(redeemScopedLinkAction);

/** The dialog's state after `actions`, as its reducer folds them. */
function stateAfter(actions: JoinDialogAction[], from: JoinDialogState = JOIN_DIALOG_START) {
  return actions.reduce(joinDialogReducer, from);
}

/** A person typed `code` (and a name) into a freshly opened dialog. */
function typed(code: string, name = ""): JoinDialogState {
  return stateAfter([
    { kind: "open", prefill: "" },
    { kind: "link", value: code },
    { kind: "name", value: name },
  ]);
}

/** The request went out (`times` responses said it waits), the link and name kept. */
function waiting(state: JoinDialogState, times = 1): JoinDialogState {
  return stateAfter(Array.from({ length: times }, () => ({ kind: "requested" as const })), state);
}

function render(state: JoinDialogState, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedJoinDialogView
        open
        portal={false}
        state={state}
        dirty={false}
        onLinkChange={() => undefined}
        onNameChange={() => undefined}
        onSubmit={async () => undefined}
        onClose={() => undefined}
      />
    </I18nProvider>,
  );
}

beforeEach(() => {
  redeem.mockReset();
});

describe("the join dialog's steps", () => {
  it("starts each opening from the prefill, grouped, and forgets what a request left", () => {
    expect(stateAfter([{ kind: "open", prefill: "7k2p9qxmab" }])).toEqual({
      ...JOIN_DIALOG_START,
      link: CODE,
    });
    const left = waiting(typed("7k2p9qxmab", "Ada"), 2);
    expect(left).toMatchObject({ pending: true, stillWaiting: true });
    expect(stateAfter([{ kind: "open", prefill: "" }], left)).toEqual(JOIN_DIALOG_START);
  });

  it("shows a typed code grouped, its dash included, and a long link as pasted", () => {
    expect(typed("7k2p9-").link).toBe("7K2P9-");
    expect(typed("7k2p9-q").link).toBe("7K2P9-Q");
    expect(typed("yapjoin1:AbC-d_e").link).toBe("yapjoin1:AbC-d_e");
  });

  it("clears the field's error once the text changes", () => {
    const failed = stateAfter([{ kind: "linkError", message: "No." }], typed("7k2p"));
    expect(failed.linkError).toBe("No.");
    expect(stateAfter([{ kind: "link", value: "7k2p9" }], failed).linkError).toBeNull();
  });

  it("goes pending on the first request, and is still waiting once a check finds it so", () => {
    const sent = waiting(typed("7k2p9qxmab"));
    expect(sent).toMatchObject({ pending: true, stillWaiting: false, link: CODE });
    const checked = waiting(sent);
    expect(checked).toMatchObject({ pending: true, stillWaiting: true, link: CODE });
    expect(waiting(checked)).toEqual(checked);
  });

  it("takes no typing while a request waits, for its fields are not on screen", () => {
    const sent = waiting(typed("7k2p9qxmab", "Ada"));
    const typing: JoinDialogAction[] = [
      { kind: "link", value: "other" },
      { kind: "name", value: "Bo" },
    ];
    expect(stateAfter(typing, sent)).toBe(sent);
  });
});

describe("the join form", () => {
  it("asks for the code or link under Join; the name waits for a Space that needs approval (#21)", () => {
    const html = render(typed("7k2p9qxmab"));
    expect(html).toContain("Invite code or link");
    expect(html).not.toContain("Name for the owner");
    expect(html).toContain(CODE);
    expect(byRole(html, "button", "Join")).not.toBeNull();
    expect(byRole(html, "button", "Check approval")).toBeNull();
  });
});

describe("a pending request", () => {
  it("offers Check approval that redeems the same link again", async () => {
    redeem
      .mockResolvedValueOnce({ outcome: "requestPending", spaceId: SPACE_ID })
      .mockResolvedValueOnce({ outcome: "joined", spaceId: SPACE_ID });

    // Join sends the request, and it waits for approval.
    const form = typed("7k2p9qxmab", " Ada ");
    await expect(attemptScopedJoin(form, enCatalog)).resolves.toEqual({ kind: "pending" });
    const state = waiting(form);

    // The dialog keeps the link, and its primary button now checks approval.
    expect(state.link).toBe(CODE);
    const html = render(state);
    expect(html).toContain(TEXT.joinRequestPending);
    expect(TEXT.joinRequestPending).toBe(
      "Your request was sent. When it is approved, press Check approval to join.",
    );
    const check = byRole(html, "button", "Check approval");
    expect(check).not.toBeNull();
    expect(check?.attrs["aria-disabled"]).not.toBe("true");
    expect(byRole(html, "button", "Join")).toBeNull();
    expect(html).not.toContain("Invite code or link");
    expect(html).not.toContain("Still waiting for approval.");

    // Check approval redeems the very same link and name again, and this time it joins.
    await expect(attemptScopedJoin(state, enCatalog)).resolves.toEqual({
      kind: "joined",
      spaceId: SPACE_ID,
    });
    expect(redeem).toHaveBeenCalledTimes(2);
    expect(redeem).toHaveBeenNthCalledWith(1, scopedSpaceQueryStore, CODE, "Ada", null);
    expect(redeem).toHaveBeenNthCalledWith(2, scopedSpaceQueryStore, CODE, "Ada", null);
  });

  it("stays pending and says it is still waiting when a check finds no approval yet", async () => {
    redeem.mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    const sent = waiting(typed("7k2p9qxmab"));
    await expect(attemptScopedJoin(sent, enCatalog)).resolves.toEqual({ kind: "pending" });
    const html = render(waiting(sent));
    expect(html).toContain("Still waiting for approval.");
    expect(byRole(html, "button", "Check approval")).not.toBeNull();
  });

  it("redeems a long join link as pasted, every time", async () => {
    const link = "yapjoin1:AbC-d_e";
    redeem.mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    const sent = waiting(typed(link));
    await attemptScopedJoin(sent, enCatalog);
    await attemptScopedJoin(waiting(sent), enCatalog);
    expect(redeem).toHaveBeenCalledTimes(2);
    expect(redeem).toHaveBeenNthCalledWith(1, scopedSpaceQueryStore, link, null, null);
    expect(redeem).toHaveBeenNthCalledWith(2, scopedSpaceQueryStore, link, null, null);
  });

  it("shows a failed check in the dialog and stays pending: no field is there for it", async () => {
    redeem.mockResolvedValue({ outcome: "error", errorCode: "code_expired" });
    const sent = waiting(typed("7k2p9qxmab"));
    await expect(attemptScopedJoin(sent, enCatalog)).resolves.toEqual({
      kind: "failed",
      message: TEXT.errorMessage("code_expired"),
    });
    // The failure is the dialog's line, not state: the request still waits, its link kept.
    expect(sent).toMatchObject({ pending: true, link: CODE, linkError: null });
  });

  it("offers Onayı kontrol et in Turkish, and its note names the button", () => {
    const html = render(waiting(typed("7k2p9qxmab")), "tr");
    expect(byRole(html, "button", "Onayı kontrol et")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain(trCatalog.scopedSpaces.joinRequestPending);
    expect(trCatalog.scopedSpaces.joinRequestPending).toContain("Onayı kontrol et");
    expect(html).not.toContain("Check approval");
    expect(render(waiting(typed("7k2p9qxmab"), 2), "tr")).toContain("Hâlâ onay bekleniyor.");
  });
});

describe("attemptScopedJoin", () => {
  it("sends the note cleaned and trimmed, and a blank one as none", async () => {
    redeem.mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    const form = stateAfter([{ kind: "note", value: "  Hi\r\nAda\tsent me  " }], typed("7k2p9qxmab"));
    await attemptScopedJoin(form, enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, "Hi\nAda sent me");
    await attemptScopedJoin(stateAfter([{ kind: "note", value: " \n " }], form), enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, null);
  });

  it("counts the note in characters and holds it to both bounds", () => {
    expect(joinNoteLength(" \u{1F600}ab ")).toBe(3);
    expect(joinNoteFits("a".repeat(JOIN_NOTE_MAX_CHARS))).toBe(true);
    expect(joinNoteFits("a".repeat(JOIN_NOTE_MAX_CHARS + 1))).toBe(false);
    // 257 four-byte characters fit the character bound, not the byte bound.
    expect(joinNoteFits("\u{1F600}".repeat(257))).toBe(false);
    expect(joinNoteToSend("   ")).toBeNull();
  });

  it("redeems the same inner link that a pasted deep link previews", async () => {
    const link = `yapjoin1:${"A".repeat(40)}`;
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    await attemptScopedJoin(typed(`yappers://spaces/join?link=${encodeURIComponent(link)}`), enCatalog);
    expect(redeem).toHaveBeenCalledWith(scopedSpaceQueryStore, link, null, null);
  });
  it("asks for a code without calling anything when the field is empty", async () => {
    await expect(attemptScopedJoin(typed("   "), enCatalog)).resolves.toEqual({
      kind: "fieldError",
      message: TEXT.joinLinkRequired,
    });
    expect(redeem).not.toHaveBeenCalled();
  });

  it("redeems the trimmed text and sends the name only when there is one", async () => {
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    await attemptScopedJoin(typed(" 7k2p9qxmab ", "  "), enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, null);
    await attemptScopedJoin(typed("yapinvite1:x", " Ada "), enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, "yapinvite1:x", "Ada", null);
  });

  it("puts a code's own failures in the code field while it is on screen", async () => {
    const form = typed("7k2p9qxmab");
    const own = ["code_malformed", "code_not_found", "code_expired", "code_unreachable"];
    for (const errorCode of own) {
      redeem.mockResolvedValueOnce({ outcome: "error", errorCode });
      await expect(attemptScopedJoin(form, enCatalog)).resolves.toEqual({
        kind: "fieldError",
        message: TEXT.errorMessage(errorCode),
      });
    }
    // A friend code says where it belongs.
    redeem.mockResolvedValueOnce({ outcome: "error", errorCode: "code_wrong_kind" });
    await expect(attemptScopedJoin(form, enCatalog)).resolves.toEqual({
      kind: "fieldError",
      message: enCatalog.shortCodes.wrongKindInSpaceField,
    });
  });

  it("puts every other failure in the dialog", async () => {
    redeem.mockResolvedValue({ outcome: "error", errorCode: "scoped_network_unavailable" });
    await expect(attemptScopedJoin(typed("7k2p9qxmab"), enCatalog)).resolves.toEqual({
      kind: "failed",
      message: TEXT.errorMessage("scoped_network_unavailable"),
    });
  });
});
