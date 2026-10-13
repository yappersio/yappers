import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActivityItemSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { canonicalStore, type CanonicalState } from "../../state/canonical/canonicalStore";
import { activityMessages as en } from "../../i18n/catalogs/en/activity";
import { activityMessages as tr } from "../../i18n/catalogs/tr/activity";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { ActivityDetails, activityActionFeedback } from "./ActivityDetails";
import { ActivityRow, ProviderActivityRow, formatRelativeTime } from "./ActivityItems";
import { ActivityWaitingGroup } from "./ActivityWaitingGroup";

const item: ActivityItemSnapshot = {
  deliveryId: "one", packetId: "packet", localDeviceId: "device", localDeviceGeneration: 1,
  direction: "outgoing", peerAccountId: "sam", deliveryRevision: 1, packetKind: "generic",
  contentType: "text/plain", byteCount: 1, createdAtMs: 100, state: "retrying",
  localDelivery: { attemptCount: 6, lastAttemptAtMs: 100, nextRetryAtMs: 200, terminalAtMs: null,
    mailboxStored: false },
  issue: { reason: "confirmation_pending", source: "local_state", retryAvailable: true,
    cancelAvailable: true, needsUserAction: false, recovery: "wait" },
};
function details(value = item, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ActivityDetails item={value} peerName="sam" onChanged={() => {}} />
  </I18nProvider>);
}

function rowAndDetails(value: ActivityItemSnapshot, locale: "en" | "tr") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ActivityRow item={value} peerName="sam" />
    <ActivityDetails item={value} peerName="sam" onChanged={() => {}} />
  </I18nProvider>);
}

function nodes(node: MarkupNode): MarkupNode[] {
  return [node, ...node.children.flatMap(nodes)];
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("Activity details' reads and words (review R3-07)", () => {
  it("takes the conversation link's account from a store subscription, not a read during render", () => {
    const ready = { kind: "ready", snapshot: { account: { state: "ready", accountId: "me".padEnd(64, "0"),
      deviceId: "d".repeat(64), deviceGeneration: 1, backupPending: false } } } as unknown as
      CanonicalState["loadState"];
    // A server render sees each store's subscription snapshot (its initial state here), never a
    // value read straight from the store while rendering.
    vi.spyOn(canonicalStore, "getInitialState").mockReturnValue({ ...canonicalStore.getState(), loadState: ready });
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <MemoryRouter>
        <ActivityDetails item={{ ...item, direction: "incoming", state: "unavailable", localDelivery: null,
          issue: { reason: "local_receipt_missing", source: "local_state", retryAvailable: false,
            cancelAvailable: false, needsUserAction: false, recovery: "check_other_device" } }}
          peerName="sam" onChanged={() => {}} />
      </MemoryRouter>
    </I18nProvider>);
    expect(byRole(html, "link", en.openConversation)).not.toBeNull();
  });

  it("names every attempt failure stage in words, in both languages, with an honest fallback", () => {
    const stages = ["route_authority", "connect", "stream", "frame", "resource", "timeout",
      "receipt_settlement"] as const;
    for (const text of [en, tr]) {
      const labels = stages.map((stage) => text.failureStageLabel(stage));
      expect(new Set(labels).size).toBe(stages.length);
      for (const [index, label] of labels.entries()) {
        expect(label).not.toBe(stages[index]);
        expect(label).not.toContain("_");
      }
      expect(text.failureStageLabel("warp_drive")).toContain("warp_drive");
    }
    expect(en.failureStageLabel("receipt_settlement")).toBe("Confirming the receipt");
    expect(en.failureStageLabel("warp_drive")).toBe("Unrecognised stage (warp_drive)");
  });
});

describe("Activity status and capabilities", () => {
  it("explains confirmation waiting, local source and last attempt before technical ids", () => {
    const html = details();
    expect(html).toContain("Waiting for the contact&#x27;s device to confirm delivery.");
    expect(html).toContain("Based on this device&#x27;s local records.");
    expect(html.indexOf("Last attempt")).toBeLessThan(html.indexOf("Technical details"));
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "button", "Cancel delivery")).not.toBeNull();
    expect(html).not.toContain("offline");
    expect(html).not.toContain("refused");
  });
  it("offers no useless Retry or Cancel for a missing inbound receipt and names the limited evidence", () => {
    const html = details({ ...item, direction: "incoming", state: "unavailable", localDelivery: null,
      issue: { reason: "local_receipt_missing", source: "local_state", retryAvailable: false,
        cancelAvailable: false, needsUserAction: false, recovery: "check_other_device" } });
    expect(html).toContain("no local receipt details");
    expect(html).toContain("does not include the original content");
    expect(html).toContain("another device");
    expect(byRole(html, "button", "Retry")).toBeNull();
    expect(byRole(html, "button", "Cancel delivery")).toBeNull();
  });
  it("speaks Turkish with the same capabilities", () => {
    const html = details(item, "tr");
    expect(html).toContain("iletimi doğrulaması bekleniyor");
    expect(byRole(html, "button", "Tekrar dene")).not.toBeNull();
  });
  it("keeps exact retry outcomes distinct from old aggregate delivered/deferred counters", () => {
    expect(activityActionFeedback({ kind: "retry", completedAtMs: 3, outcome: null }, en).message)
      .toContain("without a verified result");
    for (const text of [en, tr]) {
      const queued = text.retryOutcome("mailbox_queued");
      expect(queued).not.toEqual(text.retryOutcome("delivered"));
      expect(text.retryOutcome("not_attempted")).not.toEqual(text.retryOutcome("still_waiting"));
    }
  });
  it("uses one accessible disclosure for six waiting messages and states the bounded page scope", () => {
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ActivityWaitingGroup items={Array.from({ length: 6 }, (_, index) => ({ ...item, deliveryId: String(index) }))}
        peerName="sam" morePages selectedDeliveryId={null} onSelect={() => {}} />
    </I18nProvider>);
    expect(html).toContain("At least 6 messages to sam are waiting");
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain("Messages loaded on this page");
  });
  it.each(["en", "tr"] as const)("shows native Failed/Cancelled as neutral cancellation in both surfaces (%s)", locale => {
    const cancelled: ActivityItemSnapshot = { ...item, state: "failed", issue: { reason: "cancelled", source: "local_state",
      retryAvailable: false, cancelAvailable: false, needsUserAction: false, recovery: "none" } };
    const html = rowAndDetails(cancelled, locale);
    const markup = parseMarkup(html);
    const labels = nodes(markup).filter(node => node.attrs["data-state"] === "cancelled");
    expect(labels).toHaveLength(2);
    for (const label of labels) {
      expect(label.attrs["data-tone"]).toBe("neutral");
      expect(label.attrs["data-attention"]).toBeUndefined();
      expect(textContent(label)).toContain(locale === "en" ? "Cancelled" : "İptal edildi");
    }
    expect(textContent(markup)).not.toContain(locale === "en" ? "Failed" : "Başarısız");
    expect(byRole(html, "button", locale === "en" ? "Retry" : "Tekrar dene")).toBeNull();
  });
  it.each(["en", "tr"] as const)("keeps an expired retry period neutral in both surfaces (%s)", locale => {
    const expired: ActivityItemSnapshot = { ...item, state: "expired", issue: { reason: "expired", source: "local_state",
      retryAvailable: false, cancelAvailable: false, needsUserAction: false, recovery: "none" } };
    const markup = parseMarkup(rowAndDetails(expired, locale));
    const labels = nodes(markup).filter(node => node.attrs["data-state"] === "expired");
    expect(labels).toHaveLength(2);
    for (const label of labels) {
      expect(label.attrs["data-tone"]).toBe("neutral");
      expect(label.attrs["data-attention"]).toBeUndefined();
    }
  });
  it("retains attention tone for a stopped delivery with an available recovery action", () => {
    const stopped: ActivityItemSnapshot = { ...item, state: "failed", issue: { reason: "delivery_stopped", source: "local_state",
      retryAvailable: false, cancelAvailable: false, needsUserAction: true, recovery: "open_conversation" } };
    const markup = parseMarkup(rowAndDetails(stopped, "en"));
    const labels = nodes(markup).filter(node => node.attrs["data-state"] === "failed");
    expect(labels).toHaveLength(2);
    for (const label of labels) {
      expect(label.attrs["data-tone"]).toBe("attention");
      expect(label.attrs["data-attention"]).toBe("");
    }
    expect(textContent(markup)).toContain("Automatic delivery attempts have stopped");
  });
});

describe("Activity timestamp resilience", () => {
  it.each([NaN, Infinity, -Infinity, 9e18])("renders unknown time instead of throwing for hostile timestamp %s", (time) => {
    expect(formatRelativeTime(time, "en-US")).toBe("—");
    expect(() => renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ActivityRow item={{ ...item, createdAtMs: time }} peerName="sam" />
      <ProviderActivityRow item={{ sequence: 1, occurredAtMs: time, direction: "inbound", outcome: "accepted",
        byteCount: 1, contentIdPrefix: null, ciphertextHashPrefix: "hash", endpointIdPrefix: null, authorizedPeerAccountId: null }} />
    </I18nProvider>)).not.toThrow();
  });
});
