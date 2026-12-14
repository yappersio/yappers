import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { LocalePreference } from "../../i18n/localePreference";
import { tabsMoveFocus } from "../../shared/ui/primitive/tabsModel";
import {
  byRole,
  countRole,
  isChecked,
  isSelected,
  parseMarkup,
  textContent,
  type MarkupNode,
} from "../../test/markup";

import { enCatalog } from "../../i18n/catalogs/en";

import {
  InviteDialogContent,
  ScopedInviteDialog,
  inviteFlowAttribute,
  inviteTabs,
  type InviteTab,
} from "./ScopedInviteDialog";
import { IDLE_INVITE_FLOW_STATE, type InviteFlowState, type InviteRow } from "./inviteFlow";
import type { InviteMembers, InvitePolicyState } from "./useInviteFlow";

const SPACE_ID = "f".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);

function friend(accountId: string, displayName: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

const CONTACTS = [friend(AIKO, "Aiko Tanaka"), friend(KENJI, "Kenji Sato")];
const READY: InviteMembers = { phase: "ready", memberIds: new Set(), retry: () => undefined };
const ALL_IN: InviteMembers = { phase: "ready", memberIds: new Set([AIKO, KENJI]), retry: () => undefined };
const OPEN: InvitePolicyState = { phase: "ready", policy: "open" };
const APPROVAL: InvitePolicyState = { phase: "ready", policy: "approval" };
const INVITE_ONLY: InvitePolicyState = { phase: "ready", policy: "invite_only" };

function rowFor(
  accountId: string,
  name: string,
  status: InviteRow["status"],
  overrides: Partial<InviteRow> = {},
): InviteRow {
  return {
    person: { accountId, name },
    status,
    inviteOperationId: "1".repeat(64),
    deliveryId: "delivery",
    attempt: 1,
    ...overrides,
  };
}

function sendingRow(): InviteRow {
  return rowFor(AIKO, "Aiko Tanaka", { kind: "queued" });
}

function render({
  state = IDLE_INVITE_FLOW_STATE,
  members = READY,
  policy = OPEN,
  tab = "friends",
  manage = false,
  language = "en",
}: {
  state?: InviteFlowState;
  members?: InviteMembers;
  policy?: InvitePolicyState;
  tab?: InviteTab;
  manage?: boolean;
  language?: LocalePreference;
} = {}): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <InviteDialogContent
        state={state}
        flow={null}
        members={members}
        policy={policy}
        contacts={CONTACTS}
        spaceId={SPACE_ID}
        spaceName="Istanbul"
        initialTab={tab}
        onSettings={manage ? () => undefined : undefined}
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

describe("inviteTabs: the tabs a join policy gives", () => {
  it("gives an open and an approval Space both tabs, and an invite-only Space only Friends", () => {
    expect(inviteTabs(OPEN)).toEqual(["friends", "link"]);
    expect(inviteTabs(APPROVAL)).toEqual(["friends", "link"]);
    expect(inviteTabs(INVITE_ONLY)).toEqual(["friends"]);
  });

  it("keeps both while the policy is read or could not be", () => {
    expect(inviteTabs({ phase: "loading" })).toEqual(["friends", "link"]);
    expect(inviteTabs({ phase: "failed", errorCode: "scoped_network_unavailable" })).toEqual([
      "friends",
      "link",
    ]);
  });
});

describe("InviteDialogContent: two plain tabs", () => {
  it.each([[INVITE_ONLY, "Invite only", false], [APPROVAL, "Link, then approval", true],
    [OPEN, "Anyone with a link", true]] as const)("shows the mode and valid actions for %s", (policy, label, links) => {
    const html = render({ policy, manage: true });
    expect(html).toContain(label);
    // The join settings are an icon button with its own name, after the row's text action.
    expect(byRole(html, "button", "Joining settings")).not.toBeNull();
    expect(byRole(html, "button", "Joining")).toBeNull();
    expect(byRole(render({ policy }), "button", "Joining settings")).toBeNull();
    expect(html).toContain('data-invite-part="join-settings"');
    expect(byRole(html, "button", "Create join link") !== null).toBe(links);
  });

  it.each([
    ["open", OPEN],
    ["approval", APPROVAL],
  ] as const)("shows Friends and Link or code for an %s Space, Friends first", (_name, policy) => {
    const html = render({ policy });
    expect(byRole(html, "tablist", "Ways to invite")).not.toBeNull();
    expect(countRole(html, "tab")).toBe(2);
    expect(isSelected(html, "Friends")).toBe(true);
    expect(isSelected(html, "Link or code")).toBe(false);
    expect(countRole(html, "tabpanel")).toBe(1);
  });

  it("shows an invite-only Space no tabs and no code: only its friends", () => {
    const html = render({ policy: INVITE_ONLY });
    expect(byRole(html, "tablist")).toBeNull();
    expect(countRole(html, "tab")).toBe(0);
    expect(byRole(html, "button", "Invite Aiko Tanaka")).not.toBeNull();
    expect(html).not.toContain("Link or code");
    expect(html).not.toContain('data-scope="invite-code"');
  });

  it("holds the selected tab in the tab order and leaves the other to the arrow keys", () => {
    const tabs = render();
    const friendsTab = byRole(tabs, "tab", "Friends");
    const linkTab = byRole(tabs, "tab", "Link or code");
    expect(friendsTab?.attrs.tabindex).toBe("0");
    expect(linkTab?.attrs.tabindex).toBe("-1");
    const items = inviteTabs(OPEN).map((id) => ({ id }));
    expect(tabsMoveFocus(items, "friends", "ArrowRight")).toBe("link");
    expect(tabsMoveFocus(items, "link", "ArrowRight")).toBe("friends");
    expect(tabsMoveFocus(items, "link", "Home")).toBe("friends");
    expect(tabsMoveFocus(items, "friends", "End")).toBe("link");
  });

  it("opens on Link or code when asked, waiting for the policy before any code", () => {
    const loading = render({ policy: { phase: "loading" }, tab: "link" });
    expect(isSelected(loading, "Link or code")).toBe(true);
    expect(byRole(loading, "status", "Checking who this Space lets in\u2026")).not.toBeNull();
    const ready = render({ policy: OPEN, tab: "link" });
    expect(byRole(ready, "checkbox", "Aiko Tanaka")).toBeNull();
  });

  it("falls back to Friends when the policy closes the Link or code tab", () => {
    const html = render({ policy: INVITE_ONLY, tab: "link" });
    expect(byRole(html, "button", "Invite Aiko Tanaka")).not.toBeNull();
  });

  it("nests nothing: no list pops up, no second dialog, no code for one person", () => {
    const html = render();
    expect(byRole(html, "combobox")).toBeNull();
    expect(byRole(html, "listbox")).toBeNull();
    expect(byRole(html, "dialog")).toBeNull();
    expect(html).not.toContain('data-scope="combobox"');
    expect(html).not.toContain("A code for one person");
    expect(html).not.toContain("Make a code");
  });
});

describe("the Friends tab", () => {
  it("gives every friend not in the Space their own Invite, and no one else one", () => {
    const html = render({ members: { phase: "ready", memberIds: new Set([KENJI]), retry: () => undefined } });
    expect(byRole(html, "checkbox", "Aiko Tanaka")).not.toBeNull();
    expect(byRole(html, "checkbox", "Kenji Sato")).toBeNull();
    expect(byRole(html, "button", "Invite Aiko Tanaka")).not.toBeNull();
    expect(byRole(html, "button", "Invite Kenji Sato")).toBeNull();
    expect(byRole(html, "button", "Invite")).toBeNull();
    expect(byRole(html, "button", "Cancel")).toBeNull();
  });

  it("keeps multi-select, and names the multi-person run by what is ticked", () => {
    const html = render({
      state: { ...IDLE_INVITE_FLOW_STATE, chosen: [{ accountId: AIKO, name: "Aiko Tanaka" }] },
    });
    expect(isChecked(html, "Aiko Tanaka")).toBe(true);
    expect(isChecked(html, "Kenji Sato")).toBe(false);
    expect(byRole(html, "button", "Invite selected")?.attrs["aria-disabled"]).not.toBe("true");
  });

  it("shows a spinner in the row being invited, then a non-action Sent there", () => {
    const sending = render({
      state: { ...IDLE_INVITE_FLOW_STATE, rows: [rowFor(AIKO, "Aiko Tanaka", { kind: "sending" })] },
    });
    expect(byRole(sending, "status", "Sending the invite to Aiko Tanaka…")).not.toBeNull();
    expect(byRole(sending, "button", "Invite Aiko Tanaka")).toBeNull();
    expect(byRole(sending, "button", "Invite Kenji Sato")).not.toBeNull();

    for (const status of ["queued", "delivered"] as const) {
      const html = render({ state: { ...IDLE_INVITE_FLOW_STATE, rows: [rowFor(AIKO, "Aiko Tanaka", { kind: status })] } });
      expect(byRole(html, "status", "Invite sent to Aiko Tanaka")).not.toBeNull();
      expect(byRole(html, "button", "Invite Aiko Tanaka")).toBeNull();
    }
  });

  it("keeps a failed row actionable with its own error and Retry", () => {
    const html = render({
      state: {
        ...IDLE_INVITE_FLOW_STATE,
        rows: [rowFor(AIKO, "Aiko Tanaka", {
          kind: "failed",
          errorCode: "packet_delivery_failed",
          retryable: true,
        })],
      },
    });
    expect(byRole(html, "alert", enCatalog.inviteFlow.sending.failure("packet_delivery_failed"))).not.toBeNull();
    expect(byRole(html, "button", "Retry the invite for Aiko Tanaka")).not.toBeNull();
    expect(byRole(html, "button", "Invite Aiko Tanaka")).toBeNull();
  });

  it("waits for the member list before offering anyone", () => {
    const html = render({ members: { phase: "loading", memberIds: null, retry: () => undefined } });
    expect(html).toContain('data-availability="loading"');
    expect(byRole(html, "checkbox", "Aiko Tanaka")).toBeNull();
  });

  it("says when every friend is in, and points to the other tab", () => {
    const html = render({ members: ALL_IN });
    expect(html).toContain('data-availability="everyone_in"');
    expect(html).toContain("All your friends are already in this Space.");
    expect(byRole(html, "button", "Share a link or code")).not.toBeNull();
  });

  it("points nowhere when the Space takes no code", () => {
    const html = render({ members: ALL_IN, policy: INVITE_ONLY });
    expect(html).toContain("All your friends are already in this Space.");
    expect(byRole(html, "button", "Share a link or code")).toBeNull();
  });

  it("puts Invites you sent under the friends", () => {
    const html = render();
    const text = textContent(pane(html, "compose"));
    expect(text.indexOf("Kenji Sato")).toBeLessThan(text.indexOf("Invites you sent"));
    expect(byRole(html, "region", "Invites you sent")).not.toBeNull();
  });
});

describe("the sending view shares one stage with the tabs", () => {
  it("hides the sending view from every reader while the tabs show", () => {
    const sending = pane(render(), "sending");
    expect("inert" in sending.attrs).toBe(true);
    expect(sending.attrs["aria-hidden"]).toBe("true");
  });

  it("morphs to the sending view, hiding and disabling the tabs", () => {
    const html = render({ state: SENDING });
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
      const html = render({ state });
      expect(html.match(/data-pane="compose"/gu)).toHaveLength(1);
      expect(html.match(/data-pane="sending"/gu)).toHaveLength(1);
    }
  });

  it("marks the stage busy only while anyone is still being invited", () => {
    expect(render({ state: SENDING })).not.toContain('data-busy=""');
    const working: InviteFlowState = {
      ...SENDING,
      rows: [{ ...sendingRow(), status: { kind: "sending" } }],
    };
    expect(render({ state: working })).toContain('data-part="stage" data-phase="sending" data-busy=""');
  });
});

describe("in Turkish", () => {
  it("names both tabs and the list", () => {
    const html = render({ language: "tr" });
    expect(byRole(html, "tab", "Arkada\u015flar")).not.toBeNull();
    expect(byRole(html, "tab", "Kod / ba\u011flant\u0131")).not.toBeNull();
    expect(html).toContain("G\u00f6nderdi\u011fin davetler");
  });

  it("gives each row its own action and says Gönderildi once it went out", () => {
    const ready = render({ language: "tr" });
    expect(byRole(ready, "button", "Aiko Tanaka ki\u015fisini davet et")).not.toBeNull();
    const sent = render({
      language: "tr",
      state: { ...IDLE_INVITE_FLOW_STATE, rows: [rowFor(AIKO, "Aiko Tanaka", { kind: "queued" })] },
    });
    expect(byRole(sent, "status", "Aiko Tanaka ki\u015fisine davet g\u00f6nderildi")).not.toBeNull();
    expect(sent).toContain("G\u00f6nderildi");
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
          contacts={CONTACTS}
        />
      </I18nProvider>,
    );
    expect(html).toBe("");
  });
});
