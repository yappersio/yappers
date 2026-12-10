import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";

const lock = vi.hoisted(() => ({ hidden: false }));
vi.mock("../../chatLock/chatLockStore", async (importActual) => {
  const actual = await importActual<typeof import("../../chatLock/chatLockStore")>();
  return { ...actual, useChatLockHides: () => lock.hidden };
});

import { HistoryRequestRow } from "./HistoryRequestRow";

const accountId = "a".repeat(64);
const peerAccountId = "b".repeat(64);

function render(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <HistoryRequestRow accountId={accountId} peerAccountId={peerAccountId} name="Deniz" />
    </I18nProvider>,
  );
}

describe("the history drawer row under the chat lock", () => {
  it("shows only while a locked chat's session is open", () => {
    lock.hidden = true;
    expect(render()).not.toContain('data-scope="profile-action" data-part="row"');
    lock.hidden = false;
    expect(render()).toContain('data-scope="profile-action" data-part="row"');
  });
});
