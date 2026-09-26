import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { RelayStatusEvent } from "../../bridge/relaySettingsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import {
  RELAY_TOAST_DURATION_MS,
  RelayStatusToastView,
  RelayToastTimer,
  relayToastFor,
  type RelayToast,
} from "./RelayStatusToast";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const FELL_BACK: RelayStatusEvent = {
  status: { kind: "fallen_back", home: "https://default.example.org/", seq: 1 },
  notice: "fell_back",
};

const RECOVERED: RelayStatusEvent = {
  status: { kind: "custom", home: "https://relay.example.org:8443/", seq: 1 },
  notice: "recovered",
};

function toast(id: number, notice: RelayToast["notice"] = "fell_back"): RelayToast {
  return { id, notice, host: "relay.example.org" };
}

function render(shown: RelayToast | null, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <RelayStatusToastView
        toast={shown}
        onDismiss={() => {}}
        onHover={() => {}}
        onFocusWithin={() => {}}
      />
    </I18nProvider>,
  );
}

describe("relayToastFor", () => {
  it("shows a toast for a notice only", () => {
    expect(
      relayToastFor({ status: { kind: "custom_connecting", home: null, seq: 1 }, notice: null }, null, 1),
    ).toBeNull();
    expect(relayToastFor(FELL_BACK, ["https://relay.example.org/"], 2)).toEqual({
      id: 2,
      notice: "fell_back",
      host: "relay.example.org",
    });
    expect(
      relayToastFor(FELL_BACK, ["https://a.example.org/", "https://b.example.org/"], 3),
    ).toEqual({ id: 3, notice: "fell_back", host: null });
    expect(relayToastFor(FELL_BACK, null, 4)?.host).toBeNull();
    expect(relayToastFor(RECOVERED, null, 5)).toEqual({
      id: 5,
      notice: "recovered",
      host: "relay.example.org:8443",
    });
  });
});

describe("RelayToastTimer", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("dismisses a toast by itself after its time", () => {
    const changes: (RelayToast | null)[] = [];
    const timer = new RelayToastTimer((next) => changes.push(next));
    timer.show(toast(1));
    vi.advanceTimersByTime(RELAY_TOAST_DURATION_MS - 1);
    expect(changes).toEqual([toast(1)]);
    vi.advanceTimersByTime(1);
    expect(changes).toEqual([toast(1), null]);
  });

  it("waits while hovered or focused, then only the time left", () => {
    const changes: (RelayToast | null)[] = [];
    const timer = new RelayToastTimer((next) => changes.push(next));
    timer.show(toast(1));
    vi.advanceTimersByTime(5_000);
    timer.setPaused(true);
    vi.advanceTimersByTime(60_000);
    expect(changes).toEqual([toast(1)]);
    timer.setPaused(false);
    vi.advanceTimersByTime(2_999);
    expect(changes).toEqual([toast(1)]);
    vi.advanceTimersByTime(1);
    expect(changes).toEqual([toast(1), null]);
  });

  it("replaces an older toast with a newer one and starts its time over", () => {
    const changes: (RelayToast | null)[] = [];
    const timer = new RelayToastTimer((next) => changes.push(next));
    timer.show(toast(1));
    vi.advanceTimersByTime(6_000);
    timer.show(toast(2, "recovered"));
    vi.advanceTimersByTime(RELAY_TOAST_DURATION_MS - 1);
    expect(changes).toEqual([toast(1), toast(2, "recovered")]);
    vi.advanceTimersByTime(1);
    expect(changes).toEqual([toast(1), toast(2, "recovered"), null]);
  });

  it("dismisses a replacement by itself though the replaced toast was focused", () => {
    const changes: (RelayToast | null)[] = [];
    const timer = new RelayToastTimer((next) => changes.push(next));
    timer.show(toast(1));
    // Focus rests on the first toast's Dismiss button...
    timer.setPaused(true);
    vi.advanceTimersByTime(30_000);
    // ...and goes with it when a newer toast replaces it.
    timer.show(toast(2, "recovered"));
    vi.advanceTimersByTime(RELAY_TOAST_DURATION_MS);
    expect(changes).toEqual([toast(1), toast(2, "recovered"), null]);
  });

  it("closes on the dismiss button and forgets a pause", () => {
    const changes: (RelayToast | null)[] = [];
    const timer = new RelayToastTimer((next) => changes.push(next));
    timer.show(toast(1));
    timer.setPaused(true);
    timer.dismiss();
    expect(changes).toEqual([toast(1), null]);
    timer.dismiss();
    expect(changes).toHaveLength(2);
    timer.show(toast(2));
    vi.advanceTimersByTime(RELAY_TOAST_DURATION_MS);
    expect(changes).toEqual([toast(1), null, toast(2), null]);
    timer.dispose();
  });
});

describe("RelayStatusToastView", () => {
  it("renders an empty region without a toast, and never a live region", () => {
    const html = render(null);
    expect(html).not.toContain("relay-status-toast\"");
    expect(html).not.toContain("<button");
    for (const shown of [null, toast(1), toast(2, "recovered")]) {
      const markup = render(shown);
      expect(markup).not.toContain("aria-live");
      expect(markup).not.toContain("role=");
    }
  });

  it("says a relay fell back and came back, with a dismiss button", () => {
    const fellBack = render(toast(1));
    expect(fellBack).toContain(
      "Your relay relay.example.org isn&#x27;t answering. Hub switched to the default relays.",
    );
    expect(fellBack).toContain('aria-label="Dismiss"');
    expect(render({ id: 2, notice: "fell_back", host: null })).toContain(
      "Your relays aren&#x27;t answering.",
    );
    expect(render(toast(3, "recovered"))).toContain(
      "Your relay relay.example.org is answering again. Hub is using it.",
    );
  });

  it("speaks Turkish", () => {
    expect(render(toast(1), "tr")).toContain("relay.example.org sunucun yanıt vermiyor.");
    expect(render(toast(2, "recovered"), "tr")).toContain(
      "relay.example.org sunucun yeniden yanıt veriyor.",
    );
    expect(render(toast(3), "tr")).toContain('aria-label="Kapat"');
  });
});
