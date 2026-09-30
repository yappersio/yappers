import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { LocalePreference } from "../../i18n/localePreference";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { InviteDialogContent, ScopedInviteDialog, inviteFlowAttribute } from "./ScopedInviteDialog";
import { IDLE_INVITE_FLOW_STATE, type InviteFlowState, type InviteRow } from "./inviteFlow";
import type { InviteMembers } from "./useInviteFlow";

const SPACE_ID = "f".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);

function friend(accountId: string, displayName: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, revision: 1 },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

const CONTACTS = [friend(AIKO, "Aiko Tanaka"), friend(KENJI, "Kenji Sato")];
const READY: InviteMembers = { phase: "ready", memberIds: new Set(), retry: () => undefined };

function sendingRow(): InviteRow {
  return {
    person: { accountId: AIKO, name: "Aiko Tanaka" },
    status: { kind: "queued" },
    deliveryId: "delivery",
    attempt: 1,
  };
}

function render(
  state: InviteFlowState,
  members: InviteMembers = READY,
  language: LocalePreference = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <InviteDialogContent
        state={state}
        flow={null}
        members={members}
        contacts={CONTACTS}
        spaceId={SPACE_ID}
        spaceName="Istanbul"
        canManageJoinPolicy
        onCancel={() => undefined}
      />
    </I18nProvider>,
  );
}

function pane(html: string, name: "compose" | "sending"): MarkupNode {
  const found = findPane(parseMarkup(html), name);
  if (found === null) throw new Error(`no ${name} pane`);
  return found;
}

function findPane(node: MarkupNode, name: string): MarkupNode | null {
  if (node.attrs["data-pane"] === name) return node;
  for (const child of node.children) {
    const found = findPane(child, name);
    if (found !== null) return found;
  }
  return null;
}

const SENDING: InviteFlowState = { ...IDLE_INVITE_FLOW_STATE, phase: "sending", rows: [sendingRow()] };

describe("InviteDialogContent: the picker and the sending view share one stage", () => {
  it("shows the picker first, with the ways to share under it", () => {
    const html = render(IDLE_INVITE_FLOW_STATE);
    expect(html).toContain('data-part="stage" data-phase="compose"');
    expect(pane(html, "compose").attrs.inert).toBeUndefined();
    expect(byRole(html, "combobox", "Friends to invite")).not.toBeNull();
    const text = textContent(pane(html, "compose"));
    expect(text.indexOf("Cancel")).toBeLessThan(text.indexOf("Share it yourself"));
    expect(text.indexOf("Share it yourself")).toBeLessThan(text.indexOf("A code for one person"));
  });

  it("hides the sending view from every reader while the picker shows", () => {
    const html = render(IDLE_INVITE_FLOW_STATE);
    const sending = pane(html, "sending");
    expect("inert" in sending.attrs).toBe(true);
    expect(sending.attrs["aria-hidden"]).toBe("true");
  });

  it("morphs to the sending view, hiding and disabling the picker", () => {
    const html = render(SENDING);
    expect(html).toContain('data-part="stage" data-phase="sending"');
    const compose = pane(html, "compose");
    expect("inert" in compose.attrs).toBe(true);
    expect(compose.attrs["aria-hidden"]).toBe("true");
    const sending = pane(html, "sending");
    expect("inert" in sending.attrs).toBe(false);
    expect(textContent(sending)).toContain("Aiko Tanaka");
    expect(html).toContain('data-disabled=""');
  });

  it("keeps both panes in the markup, so the dialog keeps its size through the morph", () => {
    for (const state of [IDLE_INVITE_FLOW_STATE, SENDING]) {
      const html = render(state);
      expect(html.match(/data-pane="compose"/gu)).toHaveLength(1);
      expect(html.match(/data-pane="sending"/gu)).toHaveLength(1);
    }
  });

  it("marks the stage busy only while anyone is still being invited", () => {
    expect(render(SENDING)).not.toContain('data-busy=""');
    const working: InviteFlowState = {
      ...SENDING,
      rows: [{ ...sendingRow(), status: { kind: "sending" } }],
    };
    expect(render(working)).toContain('data-part="stage" data-phase="sending" data-busy=""');
  });

  it("waits for the member list before offering anyone", () => {
    const html = render(IDLE_INVITE_FLOW_STATE, { phase: "loading", memberIds: null, retry: () => undefined });
    expect(html).toContain('data-availability="loading"');
    expect(byRole(html, "combobox", "Friends to invite")).toBeNull();
  });

  it("tells the friends who are all in the Space from having no friends", () => {
    const allIn: InviteMembers = { phase: "ready", memberIds: new Set([AIKO, KENJI]), retry: () => undefined };
    expect(render(IDLE_INVITE_FLOW_STATE, allIn)).toContain('data-availability="everyone_in"');
  });

  it("offers a code for one person only to a friend who is not in the Space", () => {
    const html = render(IDLE_INVITE_FLOW_STATE);
    expect(byRole(html, "button", "Make a code")).not.toBeNull();
    const allIn: InviteMembers = { phase: "ready", memberIds: new Set([AIKO, KENJI]), retry: () => undefined };
    const shut = render(IDLE_INVITE_FLOW_STATE, allIn);
    expect(byRole(shut, "button", "Make a code")?.attrs["aria-disabled"]).toBe("true");
    expect(shut).toContain("All your friends are already in this Space.");
  });

  it("reads in Turkish", () => {
    const html = render(IDLE_INVITE_FLOW_STATE, READY, "tr");
    expect(html).toContain("Kendin payla\u015f");
    expect(html).toContain("Tek ki\u015fi i\u00e7in kod");
  });
});

describe("inviteFlowAttribute: what the frame is doing, for the looks", () => {
  it("is compose on the picker, sending on the view, and returned on the picker after a run", () => {
    expect(inviteFlowAttribute({ phase: "compose", finished: false })).toBe("compose");
    expect(inviteFlowAttribute({ phase: "sending", finished: false })).toBe("sending");
    expect(inviteFlowAttribute({ phase: "compose", finished: true })).toBe("returned");
  });
});

describe("ScopedInviteDialog", () => {
  it("renders nothing while it is closed", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedInviteDialog
          spaceId={SPACE_ID}
          spaceName="Istanbul"
          open={false}
          onClose={() => undefined}
          canManageJoinPolicy
          contacts={CONTACTS}
        />
      </I18nProvider>,
    );
    expect(html).toBe("");
  });
});
