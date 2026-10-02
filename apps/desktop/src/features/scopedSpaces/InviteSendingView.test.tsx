import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { LocalePreference } from "../../i18n/localePreference";
import { byRole, countRole, parseMarkup, textContent } from "../../test/markup";

import { InviteSendingView, inviteInFlight, inviteTickState } from "./InviteSendingView";
import type { InviteRow, InviteStatus } from "./inviteFlow";

const NOTHING = () => undefined;

function row(name: string, status: InviteStatus): InviteRow {
  return {
    person: { accountId: name.toLowerCase().padEnd(64, "0").slice(0, 64), name },
    status,
    inviteOperationId: null,
    deliveryId: null,
    attempt: 1,
  };
}

function render(rows: readonly InviteRow[], language: LocalePreference = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <InviteSendingView rows={rows} onRetry={NOTHING} onRetryAll={NOTHING} onBack={NOTHING} />
    </I18nProvider>,
  );
}

const MIXED: InviteRow[] = [
  row("Aiko", { kind: "delivered" }),
  row("Kenji", { kind: "queued" }),
  row("Mert", { kind: "sending" }),
  row("Elif", { kind: "failed", errorCode: "packet_delivery_failed", retryable: true }),
];

describe("InviteSendingView: one row per person, each in its own state", () => {
  it("lists every person with what is known of their invite, in plain words", () => {
    const html = render(MIXED);
    expect(byRole(html, "list", "Invite progress")).not.toBeNull();
    expect(countRole(html, "listitem")).toBe(4);
    const text = textContent(parseMarkup(html));
    expect(text).toContain("Aiko");
    expect(text).toContain("They have the invite.");
    expect(text).toContain("It arrives when they come online.");
    expect(text).toContain("Sending the invite");
    expect(text).toContain("The message couldn't be queued on this device.");
    for (const label of ["Delivered", "Queued", "Sending", "Not sent"]) expect(text).toContain(label);
  });

  it("marks each row with its state, for the looks to dress", () => {
    const html = render(MIXED);
    for (const kind of ["delivered", "queued", "sending", "failed"]) {
      expect(html).toContain(`data-status="${kind}"`);
    }
  });

  it("numbers the rows so the looks can bring them in one after the other", () => {
    const html = render(MIXED);
    expect(html).toContain("--i:0");
    expect(html).toContain("--i:3");
  });

  it("does not claim delivery for a queued invite", () => {
    const html = render([row("Kenji", { kind: "queued" })]);
    expect(html).not.toContain("Delivered");
    expect(html).not.toContain("They have the invite.");
  });

  it("offers Retry on a person whose invite did not go out, named for them", () => {
    const html = render(MIXED);
    expect(byRole(html, "button", "Retry the invite for Elif")).not.toBeNull();
    // Retry for Elif, and Back.
    expect(countRole(html, "button")).toBe(2);
  });

  it("offers no Retry for a failure a retry cannot cure", () => {
    const html = render([row("Elif", { kind: "failed", errorCode: "scoped_rejected", retryable: false })]);
    expect(html).toContain("You can&#x27;t invite people to this Space any more.");
    expect(byRole(html, "button", "Retry the invite for Elif")).toBeNull();
  });

  it("counts how many are done, and cannot go back while anyone is still being invited", () => {
    const busy = render(MIXED);
    expect(busy).toContain("3 of 4 done");
    expect(byRole(busy, "button", "Back")?.attrs["aria-disabled"]).toBe("true");
    expect(busy).toContain('data-busy=""');
    // Retry all waits until nobody is being invited.
    expect(byRole(busy, "button", "Retry failed")).toBeNull();
  });

  it("goes back freely once everyone is settled, and offers to retry them all if some failed", () => {
    const settled = render([
      row("Aiko", { kind: "delivered" }),
      row("Elif", { kind: "failed", errorCode: "delivery_expired", retryable: true }),
    ]);
    expect(byRole(settled, "button", "Back")?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(settled, "button", "Retry failed")).not.toBeNull();
    expect(settled).not.toContain('data-busy=""');
  });

  it("draws the motif as decoration only", () => {
    const html = render(MIXED);
    expect(html).toContain('data-part="motif" aria-hidden="true"');
  });

  it("reads in Turkish", () => {
    const html = render(MIXED, "tr");
    expect(byRole(html, "list", "Davet durumu")).not.toBeNull();
    expect(html).toContain("\u00c7evrimi\u00e7i oldu\u011funda ona ula\u015f\u0131r.");
    expect(byRole(html, "button", "Elif i\u00e7in daveti yeniden dene")).not.toBeNull();
    expect(html).toContain("4 ki\u015fiden 3 tamam");
  });
});

describe("the row states", () => {
  it("draws each state with the delivery tick of the messages", () => {
    expect(inviteTickState({ kind: "sending" })).toBe("sending");
    expect(inviteTickState({ kind: "queued" })).toBe("queued");
    expect(inviteTickState({ kind: "delivered" })).toBe("delivered");
    expect(inviteTickState({ kind: "failed", errorCode: "x", retryable: true })).toBe("failed");
  });

  it("is in flight while any row is sending", () => {
    expect(inviteInFlight(MIXED)).toBe(true);
    expect(inviteInFlight(MIXED.filter((entry) => entry.status.kind !== "sending"))).toBe(false);
    expect(inviteInFlight([])).toBe(false);
  });
});
