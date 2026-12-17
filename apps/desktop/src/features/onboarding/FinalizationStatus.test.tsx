import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";
import type { MailboxSignupProgress } from "../../bridge/mailboxSettingsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { FinalizationStatus } from "./FinalizationStatus";

const mailbox = vi.hoisted(() => ({ signup: null as MailboxSignupProgress | null }));
vi.mock("../mailbox/useMailboxSignup", () => ({ useMailboxSignup: () => mailbox.signup }));

const snapshot: AppSnapshot = {
  revision: 4,
  backend: {
    storeOpen: true,
    schemaVersion: 1,
    supportedSchemaVersion: 1,
    contentStorageDegraded: false,
    network: { state: "starting" },
  },
  account: {
    state: "ready",
    accountId: "account-a",
    deviceId: "device-a",
    deviceGeneration: 2,
    profile: null,
    friendInvite: null,
    contacts: [],
    devices: {
      manifestId: "manifest-a",
      items: [{
        deviceId: "device-a",
        deviceGeneration: 2,
        status: "active",
        isLocal: true,
        irohEndpointId: null,
        name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
      }],
    },
    isAdmin: true,
    backupPending: false,
  },
};

function markup(onContinue?: () => void): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <FinalizationStatus snapshot={snapshot} onContinue={onContinue ?? (() => {})} />
    </I18nProvider>,
  );
}

beforeEach(() => {
  mailbox.signup = null;
});

describe("the ready step's mailbox signup", () => {
  it("stays quiet when no solve runs", () => {
    const html = markup();
    expect(html).toContain('data-state="closed"');
    expect(html).not.toContain(enCatalog.mailbox.signup.progress);
  });

  it("shows the calm note and keeps Continue available", () => {
    mailbox.signup = { bits: 12, startedAt: 1_700_000_000_000 };
    const html = markup();
    expect(html).toContain(enCatalog.mailbox.signup.progress);
    expect(html).not.toContain(enCatalog.mailbox.signup.busy);
    expect(html).toContain('role="progressbar"');
    expect(html).not.toContain('aria-describedby="');
    expect(html).not.toMatch(/<button[^>]*disabled/);
  });

  it("adds the busy line only past 14 bits", () => {
    mailbox.signup = { bits: 15, startedAt: 1_700_000_000_000 };
    const html = markup();
    expect(html).toContain(enCatalog.mailbox.signup.progress);
    expect(html).toContain(enCatalog.mailbox.signup.busy);
  });
});
