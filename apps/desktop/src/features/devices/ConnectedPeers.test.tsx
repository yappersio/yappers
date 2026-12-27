import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { DeviceSnapshot } from "../../bridge/backend";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { deviceMessages as en } from "../../i18n/catalogs/en/devices";
import { deviceMessages as tr } from "../../i18n/catalogs/tr/devices";
import { ConnectedPeersView } from "./ConnectedPeers";
import { connectedPeerGroups, connectedPeerNames } from "./connectedPeersModel";
import type { ConnectedPeersQueryState } from "./connectedPeersQuery";

const peer = (id: string, paths: ConnectedPeer["paths"], extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "unknown", mirrorSpaceName: null, displayName: null, paths, relayHosts: [], directPaths: [],
  connectedSinceMs: null, purpose: "unknown", purposeAccountId: null, purposeDeviceId: null,
  purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null, purposeDisplayName: null,
  connectionCount: paths.length, rttMs: null, ...extra });
const snapshot = (overrides: Partial<ConnectedPeersSnapshot> = {}): ConnectedPeersSnapshot => ({
  accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  capturedAtMs: 123, available: true, partial: false, settling: false, homeRelayHost: "eu-1.relay.yappers.io",
  privateMode: false, peers: [], deviceConnections: [], ...overrides });
function render(data: ConnectedPeersSnapshot | null, locale: "en" | "tr" = "en",
  overrides: Partial<ConnectedPeersQueryState> = {}) {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ConnectedPeersView state={{ status: "ready", snapshot: data, refreshing: false, errorCode: null, ...overrides }} onRefresh={() => {}} />
  </I18nProvider>);
}
describe("Connected peers presentation", () => {
  it("only labels a matching-generation explicit negative observation offline", () => {
    const devices = ["Old", "Unknown", "Offline tablet", "Online", "Missing"].map((name, index) => ({
      deviceId: String(index).repeat(64), deviceGeneration: 2, name, isLocal: false, status: "active",
    }));
    const data = snapshot({ partial: true, deviceConnections: [false, null, false, true].map((online, index) => ({
      deviceId: devices[index]!.deviceId, deviceGeneration: index === 0 ? 1 : 2, online, lastSeenMs: null,
    })) });
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ConnectedPeersView devices={devices as never} state={{ status: "ready", snapshot: data, refreshing: false, errorCode: null }} onRefresh={() => {}} />
    </I18nProvider>);
    expect(html).toContain("Offline tablet");
    expect(html.match(/data-path="offline"/g)).toHaveLength(1);
  });
  it("never disables Refresh, so focus stays on it; Updating only while a pressed read runs (R3-04)", () => {
    const idle = byRole(render(snapshot()), "button", "Refresh");
    expect(idle).not.toBeNull();
    expect(idle?.attrs.disabled).toBeUndefined();
    const pressed = render(snapshot(), "en", { refreshing: true });
    expect(pressed).toContain(en.connectedUpdating);
    expect(byRole(pressed, "button", "Refresh")?.attrs.disabled).toBeUndefined();
    expect(render(snapshot())).not.toContain(en.connectedUpdating);
  });
  it("distinguishes unavailable observation from an observed empty endpoint", () => {
    expect(render(snapshot({ available: false }))).toContain("aren&#x27;t available yet");
    expect(render(snapshot({ available: false }))).not.toContain("0 connected");
    expect(render(snapshot())).toContain("0 connected");
  });
  it.each([{ locale: "en" as const, text: en }, { locale: "tr" as const, text: tr }])(
    "does not claim there are no peers when the $locale reading is incomplete",
    ({ locale, text }) => {
      const html = render(snapshot({ partial: true }), locale);
      expect(html).toContain(text.connectedPartial);
      expect(html).toContain(text.connectedCount(0, true));
      expect(html).not.toContain(text.connectedEmpty);
      expect(render(snapshot(), locale)).toContain(text.connectedEmpty);
    },
  );
  it.each([{ locale: "en" as const, text: en }, { locale: "tr" as const, text: tr }])(
    "announces the first read failure without a stuck loading claim in $locale",
    ({ locale, text }) => {
      const html = render(null, locale, { status: "error", errorCode: "friend_network_unavailable" });
      expect(html).toContain(text.connectedReadFailed);
      expect(html).not.toContain(text.connectedLoading);
      expect(html).not.toContain(text.connectedUpdating);
      expect(html).not.toContain('data-scope="skeleton"');
      expect(render(null, locale)).toContain(text.connectedLoading);
    },
  );
  it("shows the real direct-path class and relay host, never an address", () => {
    const lan = peer("c", ["direct"], { directPaths: ["direct_lan"], purpose: "friend", kind: "person" });
    const internet = peer("d", ["direct"], { directPaths: ["direct_internet"], purpose: "friend", kind: "person" });
    const relayed = peer("e", ["relayed"], { relayHosts: ["eu-1.relay.yappers.io"], purpose: "friend", kind: "person" });
    const html = render(snapshot({ peers: [lan, internet, relayed] }));
    expect(html).toContain(en.connectedDirectLan);
    expect(html).toContain(en.connectedDirectInternet);
    expect(html).toContain(en.connectedRelayHost("eu-1"));
    expect(html).not.toContain("127.0.0.1");
    expect(html).toContain(en.networkLinksValue(2, 1));
  });
  it("renders Turkish and shortest-RTT wording", () => {
    const html = render(snapshot({ peers: [{ ...peer("c", ["direct"]), rttMs: 3, connectionCount: 2 }] }), "tr");
    expect(html).toContain("Bağlantılar"); expect(html).toContain("Doğrudan");
    expect(html).toContain(tr.orbitRtt(3));
  });
  it("names servers by role, separates them from people and counts only people", () => {
    const friend = peer("c", ["direct"], { accountId: "f".repeat(64), kind: "person", purpose: "friend",
      purposeAccountId: "f".repeat(64), displayName: "serhan" });
    const mailbox = peer("d", ["relayed"], { kind: "mailbox", purpose: "mailbox",
      relayHosts: ["eu-1.relay.yappers.io"] });
    const mirror = peer("e", ["relayed"], { kind: "mirror", purpose: "mirror",
      purposeSpaceId: "9".repeat(64), purposeSpaceName: "Book club" });
    const unknown = peer("b", ["direct"], { kind: "unknown" });
    const data = snapshot({ peers: [friend, mailbox, mirror, unknown] });
    const groups = connectedPeerGroups(data);
    expect(groups.people.map((row) => row.kind)).toEqual(["person"]);
    expect(groups.servers.map((row) => row.kind)).toEqual(["mailbox", "mirror"]);
    expect(groups.other.map((row) => row.kind)).toEqual(["unknown"]);
    const names = connectedPeerNames(data, en, (accountId) => accountId === "f".repeat(64) ? "serhan" : null);
    expect([...names.values()]).toEqual(["serhan", en.connectedServerMailbox,
      en.connectedServerMirror("Book club"), en.connectedUnknown]);
    const html = render(data);
    expect(html).toContain(en.connectedCount(1, false));
    expect(html).toContain(en.connectedServersTitle);
    expect(html).toContain(en.connectedOtherTitle);
    expect(html).toContain(en.connectedServerMirror("Book club"));
  });
  it("names a connected own device from the same source as Device details", () => {
    const omarchy = peer("c", ["direct"], {
      kind: "own_device", accountId: "a".repeat(64), isSibling: true,
      deviceId: "d".repeat(64), deviceGeneration: 2,
    });
    const data = snapshot({ peers: [omarchy] });
    const devices: DeviceSnapshot[] = [{
      deviceId: "d".repeat(64), deviceGeneration: 2, status: "active", isLocal: false,
      irohEndpointId: null, name: "omarchy", platform: "linux", addedAtMs: 1, lastActiveAtMs: 2,
      unused: false, unseenSinceRestore: false, inactive: false,
    }];
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ConnectedPeersView devices={devices} state={{ status: "ready", snapshot: data, refreshing: false, errorCode: null }} onRefresh={() => {}} />
    </I18nProvider>);
    expect(html).toContain("omarchy");
    expect(html).not.toContain(en.otherDevice(null));
  });
  it("shows a Space member's Space and connected-since time in the row", () => {
    const member = peer("e", ["direct"], { accountId: "f".repeat(64), kind: "person", purpose: "space_member",
      purposeAccountId: "f".repeat(64), purposeSpaceId: "9".repeat(64), purposeSpaceName: "Book club",
      purposeDisplayName: "Ada", connectedSinceMs: 1_700_000_000_000 });
    const html = render(snapshot({ peers: [member] }));
    expect(html).toContain("Ada");
    expect(html).toContain("Book club");
    expect(html).toContain(en.connectedSince);
  });
});
