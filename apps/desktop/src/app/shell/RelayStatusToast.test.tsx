import { describe, expect, it, vi } from "vitest";

import type { RelayStatusEvent } from "../../bridge/relaySettingsBridge";
import { networkMessages } from "../../i18n/catalogs/en/network";
import { networkMessages as networkMessagesTr } from "../../i18n/catalogs/tr/network";
import { relayToastFor, relayToastMessage, type RelayToast } from "./RelayStatusToast";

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

describe("relayToastFor", () => {
  it("resolves to null for an event with no notice", () => {
    expect(
      relayToastFor({ status: { kind: "custom_connecting", home: null, seq: 1 }, notice: null }, null),
    ).toBeNull();
  });

  it("names the single custom relay on a fallback, or none for more than one", () => {
    expect(relayToastFor(FELL_BACK, ["https://relay.example.org/"])).toEqual({
      notice: "fell_back",
      host: "relay.example.org",
    });
    expect(
      relayToastFor(FELL_BACK, ["https://a.example.org/", "https://b.example.org/"]),
    ).toEqual({ notice: "fell_back", host: null });
    expect(relayToastFor(FELL_BACK, null)?.host).toBeNull();
  });

  it("names the relay a recovery reports, from the event alone", () => {
    expect(relayToastFor(RECOVERED, null)).toEqual({
      notice: "recovered",
      host: "relay.example.org:8443",
    });
  });
});

describe("relayToastMessage", () => {
  function toast(notice: RelayToast["notice"], host: string | null): RelayToast {
    return { notice, host };
  }

  it("says a relay fell back and came back, in English", () => {
    expect(relayToastMessage(toast("fell_back", "relay.example.org"), networkMessages)).toBe(
      "Your relay relay.example.org isn't answering. Yappers switched to the default relays.",
    );
    expect(relayToastMessage(toast("fell_back", null), networkMessages)).toBe(
      "Your relays aren't answering. Yappers switched to the default relays.",
    );
    expect(relayToastMessage(toast("recovered", "relay.example.org"), networkMessages)).toBe(
      "Your relay relay.example.org is answering again. Yappers is using it.",
    );
  });

  it("speaks Turkish", () => {
    expect(relayToastMessage(toast("fell_back", "relay.example.org"), networkMessagesTr)).toContain(
      "relay.example.org sunucun yanıt vermiyor.",
    );
    expect(relayToastMessage(toast("recovered", "relay.example.org"), networkMessagesTr)).toContain(
      "relay.example.org sunucun yeniden yanıt veriyor.",
    );
  });
});
