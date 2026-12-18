import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { McpApproval } from "../../bridge/localBotMcpBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { ApprovalCard } from "./ApprovalCard";

function render(approval: McpApproval): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ApprovalCard approval={approval} friends={[]} busy={false} onDecide={vi.fn()} />
    </I18nProvider>,
  );
}

describe("a waiting action", () => {
  it("keeps a private reply draft out of the card", () => {
    const html = render({
      approval_id: "dm", tool: "send_user_dm", reason: null, created_at_ms: 1,
      expires_at_ms: Date.now() + 600_000,
      targets: { account: "ab".repeat(32), text: "TEST private draft" },
    });
    expect(html).toContain("Friend");
    expect(html).not.toContain("TEST private draft");
  });

  it("shows a Yapp's name, description, files with sizes, target and bundle", () => {
    const html = render({
      approval_id: "x", tool: "create_yapp", reason: null, created_at_ms: 1,
      expires_at_ms: Date.now() + 600_000,
      targets: {
        name: "Dice", description: "Roll a die", save: false, space: "a".repeat(64),
        channel: "c".repeat(64), bundle_hash: "f4f97a08".padEnd(64, "0"),
        files: [{ path: "index.html", bytes: 120 }, { path: "app.js", bytes: 2_048 }],
      },
    });
    expect(html).toContain("Dice");
    expect(html).toContain("Roll a die");
    expect(html).toContain("index.html");
    expect(html).toContain("app.js");
    expect(html).toContain("Channel");
    expect(html).toContain("Bundle");
    expect(html).not.toContain("Keep in your My Yapps");
  });

  it("says when a Yapp is kept in My Yapps instead of posted", () => {
    const html = render({
      approval_id: "y", tool: "create_yapp", reason: null, created_at_ms: 1,
      expires_at_ms: Date.now() + 600_000,
      targets: { name: "Dice", save: true, files: [{ path: "index.html", bytes: 1 }] },
    });
    expect(html).toContain("Keep in your My Yapps");
  });
});
