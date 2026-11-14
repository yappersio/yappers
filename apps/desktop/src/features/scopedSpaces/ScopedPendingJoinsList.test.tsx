import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPendingJoin } from "../../bridge/scopedJoinBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { PendingJoinStatus, ScopedPendingJoinsView } from "./ScopedPendingJoinsList";

const WAITING: ScopedPendingJoin = {
  spaceId: "a".repeat(64),
  spaceName: "Hamzalar",
  requestedAtMs: 1_700_000_000_000,
  status: "waiting",
  waitingForMember: false,
};

function wrap(node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>,
  );
}

function status(join: ScopedPendingJoin, busy = false): string {
  return wrap(
    <PendingJoinStatus join={join} open busy={busy} portal={false}
      onClose={() => undefined} onCancel={() => undefined} />,
  );
}

describe("the pending join list", () => {
  it("stays a list: the row opens its status while the action stays on the row", () => {
    const html = wrap(<ScopedPendingJoinsView joins={[WAITING]} />);
    expect(byRole(html, "heading", "Requests sent")).not.toBeNull();
    expect(html).toContain("Hamzalar");
    expect(html).toContain("Waiting for approval");
    expect(html).toContain('aria-haspopup="dialog"');
    expect(byRole(html, "button", "Cancel request")).not.toBeNull();
  });

  it("says a queued join waits for a member (#165)", () => {
    const queued = { ...WAITING, waitingForMember: true };
    const html = wrap(<ScopedPendingJoinsView joins={[queued]} />);
    expect(html).toContain("Waiting for a member");
    expect(html).not.toContain("Waiting for approval");
    expect(html).toContain('data-waiting-for-member=""');
  });
});

describe("a pending join's status", () => {
  it("shows the shared animation and one step line, with the request action at the bottom", () => {
    const html = status(WAITING);
    expect(byRole(html, "heading", "Hamzalar")).not.toBeNull();
    expect(hasPart(html, "status", "stage")).toBe(true);
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="running"/);
    expect(html).toContain("Waiting for approval");
    expect(byRole(html, "button", "Details")).not.toBeNull();
    expect(byRole(html, "button", "Cancel request")).not.toBeNull();
    expect(html.indexOf('data-part="stage"')).toBeLessThan(html.indexOf('data-part="footer"'));
  });

  it("replaces the animation with the declined result in the same stage", () => {
    const html = status({ ...WAITING, status: "declined" });
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="result"/);
    expect(html).toContain("Request declined");
    expect(byRole(html, "button", "Dismiss")).not.toBeNull();
  });
});
