// Forward behaviour (docs/design/webxdc-extensions.md): content a newer Yappers wrote shows
// "needs a newer version" with the existing Update action, in every language, and never opens
// or renders wrongly.

import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { parseWebxdcAppRoom, parseWebxdcChannelInstance } from "../../bridge/webxdcBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { HubMessageRow } from "../../shared/ui/composite/HubMessageRow";
import { rowContent } from "../scopedSpaces/ScopedMessageRow";
import { WebxdcCard } from "../webxdc/WebxdcCard";
import { updateYappersAction, UpdateYappersButton } from "./UpdateYappersButton";

const updates = vi.hoisted(() => ({
  check: vi.fn(async () => undefined),
  play: vi.fn(async () => undefined),
  playManages: false,
  supported: true,
}));
vi.mock("./updateStore", () => ({
  checkForUpdates: updates.check,
  openPlayStore: updates.play,
  playManagesUpdates: () => updates.playManages,
  updatesSupported: () => updates.supported,
}));

const LOCALES = ["en", "tr", "de", "es", "fr", "pt-BR"] as const;

function inLocale(locale: (typeof LOCALES)[number], node: React.ReactNode) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>,
  );
}

const channelInstance = {
  instance: "a".repeat(32),
  roomId: "b".repeat(64),
  channelId: "c".repeat(64),
  operationId: "d".repeat(64),
  createdBy: "e".repeat(64),
  context: "group",
  manifestName: "Shop",
  iconHash: null,
  bundleHash: "f".repeat(64),
  bundleOriginId: "1".repeat(64),
  bundleFileName: "shop.xdc",
  bundleBytes: 10,
  lastSerial: 0,
  lastSeenSerial: 0,
  summary: null,
  needsNewer: true,
};

describe("forward behaviour", () => {
  beforeEach(() => {
    updates.check.mockClear();
    updates.play.mockClear();
    updates.playManages = false;
    updates.supported = true;
  });

  it("Update opens the existing update flow: the updater, or Play where Play manages it", async () => {
    await updateYappersAction()?.();
    expect(updates.check).toHaveBeenCalledWith(true);
    updates.playManages = true;
    await updateYappersAction()?.();
    expect(updates.play).toHaveBeenCalled();
    updates.playManages = false;
    updates.supported = false;
    expect(updateYappersAction()).toBeNull();
    expect(inLocale("en", <UpdateYappersButton />)).toBe("");
  });

  it("the button reuses the existing Update label in six languages", () => {
    const labels = LOCALES.map((locale) => inLocale(locale, <UpdateYappersButton />));
    expect(labels[0]).toContain(">Update<");
    expect(labels[1]).toContain(">Güncelle<");
    expect(new Set(labels).size).toBeGreaterThan(1);
  });

  it("a Yapp a newer Yappers wrote shows needs-newer and Update on its card, never Open", () => {
    const instance = parseWebxdcChannelInstance(channelInstance);
    for (const locale of LOCALES) {
      const html = inLocale(locale, (
        <WebxdcCard
          instance={instance}
          chat={{ kind: "channel", roomId: instance.roomId, channelId: instance.channelId } as never}
          selfName="me"
          senderName="host"
          bundle={{} as never}
        />
      ));
      expect(html).toContain('data-state="newer"');
    }
    const en = inLocale("en", <WebxdcCard instance={instance} chat={{} as never} selfName="me" senderName="host" bundle={{} as never} />);
    expect(en).toContain("Needs a newer Yappers");
    expect(en).toContain(">Update<");
    expect(en).not.toContain(">Open<");
  });

  it("an app room pin in a mode this build does not run parses and says so", () => {
    const room = parseWebxdcAppRoom({
      canInstall: true,
      pin: {
        name: "Points", bundleHash: "f".repeat(64), bundleBytes: 10, stateEpoch: 1, ledger: true,
        needsNewer: true, pinnedBy: "e".repeat(64), pinnedAtMs: 1, instance: null,
        bundleOperationId: null, bundleOriginId: null, bundleFileName: null, bundleMediaType: null,
        bundleCiphertextBytes: null,
      },
    });
    expect(room.pin?.needsNewer).toBe(true);
  });

  it("a channel message a newer Yappers wrote shows the needs-newer line with Update", () => {
    const message: ScopedMessage = {
      messageId: "m".repeat(64),
      createOperationId: "o".repeat(64),
      authorAccountId: "a".repeat(64),
      authorDeviceId: "e".repeat(64),
      createdAtMs: 1_700_000_000_000,
      edited: false,
      content: { kind: "needsNewerVersion" },
      delivery: null,
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
    };
    const html = inLocale("en", (
      <HubMessageRow
        messageKey="k"
        own={false}
        time={{ label: "now", dateTime: "2026-11-26T00:00:00Z" }}
        content={rowContent(message, {} as never, () => null, {} as never)}
      />
    ));
    expect(html).toContain('data-status="newer"');
    expect(html).toContain("Update Yappers to see this message");
    expect(html).toContain(">Update<");
  });
});
