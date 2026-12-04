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
import type { JoinPreviewAccess } from "./ScopedJoinPreviewView";
import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { resolveShortCode } from "../../bridge/shortCodesBridge";

vi.mock("./scopedMemberActions", () => ({ redeemScopedLinkAction: vi.fn() }));
vi.mock("../../bridge/shortCodesBridge", () => ({ resolveShortCode: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const CODE = "7K2P9-QXMAB";
const TEXT = enCatalog.scopedSpaces;
const redeem = vi.mocked(redeemScopedLinkAction);
const resolve = vi.mocked(resolveShortCode);
/** A Space lookup code as typed: `YAPPERS:` and its 26-character body. */
const LOOKUP = `YAPPERS:${"A".repeat(26)}`;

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
  options: {
    joining?: boolean;
    failure?: string | null;
    preview?: JoinPreviewState;
    previewAccess?: JoinPreviewAccess;
    submitDisabled?: boolean;
  } = {},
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
        preview={options.preview}
        previewAccess={options.previewAccess}
        submitDisabled={options.submitDisabled}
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
  resolve.mockReset();
  resolve.mockResolvedValue({ kind: "space_join", spaceId: SPACE_ID });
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
  it("offers Join for a joinable link and for one nobody answered (#165)", () => {
    expect(joinSubmitReady(preview("open"), "")).toBe(true);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "approval"), "hi")).toBe(true);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "approval"), "a".repeat(JOIN_NOTE_MAX_CHARS + 1))).toBe(false);
    expect(joinSubmitReady(preview("open", "yapjoin1:x", "invite_only"), "")).toBe(false);
    expect(joinSubmitReady(preview("alreadyMember"), "")).toBe(true);
    expect(joinSubmitReady(preview("unreachable"), "")).toBe(true);
    expect(joinSubmitReady(preview("unreachable", null), "")).toBe(true);
  });

  it("never waits for a preview: none asked for, loading, failed or not loadable all join", () => {
    for (const phase of ["idle", "loading", "failed"] as const) {
      expect(joinSubmitReady({ input: CODE, phase, answer: null }, "")).toBe(true);
      expect(joinSubmitReady({ input: LOOKUP, phase, answer: null }, "")).toBe(true);
    }
    expect(joinSubmitReady(preview("needsClick"), "")).toBe(true);
    expect(joinSubmitReady(preview("needsUpdate"), "")).toBe(true);
  });

  it("holds Join back only for an empty or partial code, or a final verdict", () => {
    expect(joinSubmitReady({ input: "", phase: "idle", answer: null }, "")).toBe(false);
    expect(joinSubmitReady({ input: "7K2P", phase: "idle", answer: null }, "")).toBe(false);
    for (const status of ["expired", "revoked", "notForYou", "invalid"]) {
      expect(joinSubmitReady(preview(status), "")).toBe(false);
    }
  });
});

/** Whether the rendered Join button can be pressed. */
function joinEnabled(html: string): boolean {
  const button = byRole(html, "button", "Join");
  expect(button).not.toBeNull();
  return !("disabled" in button!.attrs) && button!.attrs["aria-disabled"] !== "true";
}

describe("the join screen's preview states (Join never depends on a preview)", () => {
  const form = typed(LOOKUP);
  const notice = TEXT.joinPreviewNotice;
  // The markup escapes apostrophes; compare text as a person reads it.
  const show = (state: JoinPreviewState, previewAccess: JoinPreviewAccess = "allowed") =>
    render(form, "en", { preview: state, previewAccess, submitDisabled: !joinSubmitReady(state, "") })
      .replaceAll("&#x27;", "'");

  it("previews off: says so, offers no preview, and Join is enabled", () => {
    const html = show({ input: form.link, phase: "idle", answer: null }, "off");
    expect(html).toContain(notice.previewsOff);
    expect(byRole(html, "button", notice.load)).toBeNull();
    expect(joinEnabled(html)).toBe(true);
    // A host refusal that the settings did not foresee reads the same.
    const refused = show({ input: form.link, phase: "failed", answer: null, errorCode: "link_previews_off" });
    expect(refused).toContain(notice.previewsOff);
    expect(joinEnabled(refused)).toBe(true);
  });

  it("Private mode on: says so, offers no preview, and Join is enabled", () => {
    const html = show({ input: form.link, phase: "idle", answer: null }, "private");
    expect(html).toContain(notice.privateMode);
    expect(byRole(html, "button", notice.load)).toBeNull();
    expect(joinEnabled(html)).toBe(true);
  });

  it("not asked yet: offers Load preview, and Join is enabled", () => {
    const html = show({ input: form.link, phase: "idle", answer: null });
    expect(html).toContain(notice.notLoaded);
    expect(byRole(html, "button", notice.load)).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
  });

  it("loading: says Join need not wait, and Join is enabled", () => {
    const html = show({ input: form.link, phase: "loading", answer: null });
    expect(html).toContain(notice.loading);
    expect(joinEnabled(html)).toBe(true);
  });

  it("preview failed: says so with Try again, and Join is enabled", () => {
    const html = show({ input: form.link, phase: "failed", answer: null, errorCode: "scoped_network_unavailable" });
    expect(html).toContain(notice.failed);
    expect(byRole(html, "button", notice.retry)).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
  });

  it("an automatic look that finds needsClick offers Load preview, and Join is enabled", () => {
    const unasked = show(preview("needsClick"));
    expect(unasked).toContain(notice.notLoaded);
    expect(byRole(unasked, "button", notice.load)).not.toBeNull();
    expect(unasked).not.toContain(enCatalog.messageBody.invite.loadHint);
    expect(joinEnabled(unasked)).toBe(true);
  });

  it("preview loaded: shows the Space, and Join is enabled", () => {
    const html = show(preview("open"));
    expect(html).toContain("Book club");
    expect(html).toContain(enCatalog.messageBody.invite.members(3));
    expect(html).not.toContain(notice.notLoaded);
    expect(joinEnabled(html)).toBe(true);
  });

  it("a final verdict holds Join back", () => {
    expect(joinEnabled(show(preview("expired")))).toBe(false);
  });

  it("says nothing about a preview before a whole code is typed", () => {
    const html = render(typed("7k2p"), "en", { preview: { input: "7K2P", phase: "idle", answer: null } });
    expect(html).not.toContain("data-notice");
  });

  it.each(["tr", "de", "es", "fr", "pt-BR"] as const)("explains each state in %s", (locale) => {
    const html = render(form, locale, { preview: { input: form.link, phase: "idle", answer: null }, previewAccess: "private" });
    expect(html).not.toContain(notice.privateMode);
    expect(html).toMatch(/data-notice="privateMode"/);
  });
});

describe("attemptScopedJoin", () => {
  it("sends the note cleaned and trimmed, and a blank one as none", async () => {
    redeem.mockResolvedValue({ outcome: "requestPending", spaceId: SPACE_ID });
    const form = stateAfter([{ kind: "note", value: "  Hi\r\nAda\tsent me  " }], typed("7k2p9qxmab"));
    await attemptScopedJoin(form, enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, "Hi\nAda sent me", expect.any(Function), SPACE_ID);
    await attemptScopedJoin(stateAfter([{ kind: "note", value: " \n " }], form), enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, null, expect.any(Function), SPACE_ID);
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
    expect(redeem).toHaveBeenCalledWith(scopedSpaceQueryStore, link, null, null, expect.any(Function), null);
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
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, CODE, null, null, expect.any(Function), SPACE_ID);
    await attemptScopedJoin(typed("yapinvite1:x", " Ada "), enCatalog);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, "yapinvite1:x", "Ada", null, expect.any(Function), null);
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

  it("looks a code up on Join when no preview resolved it, and holds the join to that Space", async () => {
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    await expect(attemptScopedJoin(typed(LOOKUP), enCatalog)).resolves.toEqual({ kind: "joined", spaceId: SPACE_ID });
    expect(resolve).toHaveBeenCalledExactlyOnceWith(LOOKUP);
    expect(redeem).toHaveBeenLastCalledWith(scopedSpaceQueryStore, LOOKUP, null, null, expect.any(Function), SPACE_ID);
  });

  it("puts a failed code lookup in the code field, and a friend code where it belongs", async () => {
    resolve.mockRejectedValueOnce({ code: "code_not_found" });
    await expect(attemptScopedJoin(typed(LOOKUP), enCatalog)).resolves.toEqual({
      kind: "fieldError", message: TEXT.errorMessage("code_not_found"),
    });
    resolve.mockResolvedValueOnce({ kind: "friend", accountId: SPACE_ID, displayName: null, requestNeedsWork: false });
    await expect(attemptScopedJoin(typed(LOOKUP), enCatalog)).resolves.toEqual({
      kind: "fieldError", message: enCatalog.shortCodes.wrongKindInSpaceField,
    });
    expect(redeem).not.toHaveBeenCalled();
  });

  it("joins by a Space's 10-character short code, typed or in its yapp.contact/space link", async () => {
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    for (const typedText of [CODE, "7k2p9 qxmab", `https://yapp.contact/space#${CODE}`]) {
      resolve.mockClear();
      await expect(attemptScopedJoin(typed(typedText), enCatalog)).resolves.toEqual({
        kind: "joined",
        spaceId: SPACE_ID,
      });
      expect(resolve).toHaveBeenCalledExactlyOnceWith(CODE);
      expect(redeem).toHaveBeenLastCalledWith(
        scopedSpaceQueryStore, expect.stringMatching(/^7K2P9-?QXMAB$/iu), null, null, expect.any(Function), SPACE_ID,
      );
    }
  });

  it("joins by the YAPPERS code's yapp.contact/space link too", async () => {
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    await expect(
      attemptScopedJoin(typed(`https://yapp.contact/space#${"A".repeat(26)}`), enCatalog),
    ).resolves.toEqual({ kind: "joined", spaceId: SPACE_ID });
    expect(resolve).toHaveBeenCalledExactlyOnceWith(LOOKUP);
  });

  it("never looks up a long link", async () => {
    redeem.mockResolvedValue({ outcome: "joined", spaceId: SPACE_ID });
    await attemptScopedJoin(typed("yapjoin1:x"), enCatalog);
    expect(resolve).not.toHaveBeenCalled();
  });
});
