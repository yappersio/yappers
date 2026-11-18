import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import type { Locale } from "../../i18n/types";
import { byRole } from "../../test/markup";

import {
  attemptScopedJoin,
  JOIN_DIALOG_START,
  JOIN_NOTE_MAX_CHARS,
  joinNoteFits,
  joinNoteLength,
  joinNoteToSend,
  joinDialogReducer,
  joinSubmitReady,
  ScopedJoinDialogView,
  type JoinDialogAction,
  type JoinDialogState,
} from "./ScopedJoinWithLinkDialog";
import type { JoinPreviewState } from "./scopedJoinPreview";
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

/** The dialog in `state`, with the optional redemption status the opening holds. */
function render(
  state: JoinDialogState,
  locale: Locale = "en",
  options: { joining?: boolean; failure?: string | null } = {},
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedJoinDialogView
        open
        portal={false}
        state={state}
        dirty={false}
        joining={options.joining}
        failure={options.failure}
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
  it("starts each opening from the prefill, grouped, and forgets what was typed", () => {
    expect(stateAfter([{ kind: "open", prefill: "7k2p9qxmab" }])).toEqual({
      ...JOIN_DIALOG_START,
      link: CODE,
    });
    expect(stateAfter([{ kind: "open", prefill: "" }], typed("7k2p9qxmab", "Ada"))).toEqual(JOIN_DIALOG_START);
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

});

describe("the join form", () => {
  it("asks for the code or link under Join; the name waits for a Space that needs approval (#21)", () => {
    const html = render(typed("7k2p9qxmab"));
    expect(html).toContain("Invite code or link");
    expect(html).not.toContain("Name for the owner");
    expect(html).toContain(CODE);
    expect(byRole(html, "button", "Join")).not.toBeNull();
  });
});

describe("joining", () => {
  it("moves the redemption onto the shared status stage, never an inline spinner", () => {
    const html = render(typed(CODE), "en", { joining: true });
    expect(byRole(html, "heading", "Join a Space")).not.toBeNull();
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="running"/);
    expect(html).toContain("Joining…");
    expect(html).not.toContain("Invite code or link");
    expect(byRole(html, "button", "Join")).not.toBeNull();
  });

  it("comes back to the form with the failure in its feedback slot", () => {
    const html = render(typed(CODE), "en", { failure: "That Space is full." });
    expect(html).toContain("Invite code or link");
    expect(html).toContain("That Space is full.");
    expect(html).toMatch(/data-part="feedback-notice"[^>]*role="alert"/);
    expect(html.match(/data-part="feedback-notice"/g)).toHaveLength(1);
  });
});

/** A ready preview with the fields `joinSubmitReady` reads. */
function preview(status: string, linkText: string | null = "yapjoin1:x", admission = "open"): JoinPreviewState {
  return {
    input: "x", phase: "ready",
    answer: {
      status, spaceId: status === "unreachable" && linkText === null ? null : SPACE_ID,
      linkKind: "join", linkText, hintedName: null,
      details: status === "open"
        ? { spaceName: "Book club", memberCount: 3, onlineCount: 1, inviterName: null, admission, expiresAtMs: null, historyPolicy: "all" }
        : null,
    },
  } as JoinPreviewState;
}

describe("joinSubmitReady", () => {
  it("offers Join for a joinable link and for one nobody answered (#165), never for a code that did not resolve", () => {
    expect(joinSubmitReady(preview("open"), "")).toBe(true);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "approval"), "hi")).toBe(true);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "approval"), "a".repeat(JOIN_NOTE_MAX_CHARS + 1))).toBe(false);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "invite_only"), "")).toBe(false);
    expect(joinSubmitReady(preview("alreadyMember"), "")).toBe(true);
    expect(joinSubmitReady(preview("unreachable"), "")).toBe(true);
    expect(joinSubmitReady(preview("unreachable", null), "")).toBe(false);
    expect(joinSubmitReady({ input: "x", phase: "loading", answer: null }, "")).toBe(false);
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

  it("returns a queued join while nobody answered the link (#165)", async () => {
    redeem.mockResolvedValue({ outcome: "queued", spaceId: SPACE_ID });
    await expect(attemptScopedJoin(typed("yapjoin1:x"), enCatalog)).resolves.toEqual({
      kind: "queued",
      spaceId: SPACE_ID,
    });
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
