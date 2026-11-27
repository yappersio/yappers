import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ConnectedPeer, ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { deviceMessages as en } from "../../i18n/catalogs/en/devices";
import { deviceMessages as tr } from "../../i18n/catalogs/tr/devices";
import { summariseLinkMap } from "../../shared/theme/linkMapModel";
import { ConnectedPeersView } from "./ConnectedPeers";
import { connectedPeerGroups, connectedPeerNames, connectedPeersMap } from "./connectedPeersModel";
import type { ConnectedPeersQueryState } from "./connectedPeersQuery";

const peer = (id: string, paths: ConnectedPeer["paths"], extra: Partial<ConnectedPeer> = {}): ConnectedPeer => ({
  endpointId: id.repeat(64), accountId: null, deviceId: null, deviceGeneration: null, isSibling: false,
  kind: "person", mirrorSpaceName: null, displayName: null, paths, connectionCount: paths.length,
  rttMs: null, ...extra });
const snapshot = (overrides: Partial<ConnectedPeersSnapshot> = {}): ConnectedPeersSnapshot => ({
  accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  capturedAtMs: 123, available: true, partial: false, peers: [], deviceConnections: [], ...overrides });
function render(data: ConnectedPeersSnapshot | null, locale: "en" | "tr" = "en",
  overrides: Partial<ConnectedPeersQueryState> = {}) {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ConnectedPeersView state={{ status: "ready", snapshot: data, refreshing: false, errorCode: null, ...overrides }} onRefresh={() => {}} />
  </I18nProvider>);
}
describe("Connected peers presentation", () => {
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
  it("shows mixed/unknown as connected with neutral geometry, keeps same-account devices distinct", () => {
    const data = snapshot({ partial: true, peers: [peer("c", ["direct", "relayed"]), peer("d", ["unknown"])] });
    const map = connectedPeersMap(data, en, connectedPeerNames(data, en, () => null));
    expect(map.edges.every(edge => edge.path === null && edge.connected && !edge.live)).toBe(true);
    expect(map.nodes).toHaveLength(3);
    expect(summariseLinkMap(map.nodes, map.edges).status).toEqual({ kind: "live", links: 2 });
    const html = render(data);
    expect(html).toContain("At least 2 connected");
    expect(html).toContain("Direct · Relayed"); expect(html).toContain("Path unknown");
    expect(html).not.toContain("online, no live link");
    expect(html).not.toContain('data-part="pulse"');
  });
  it("renders Turkish and shortest-RTT wording without address secrets", () => {
    const html = render(snapshot({ peers: [{ ...peer("c", ["direct"]), rttMs: 0, connectionCount: 2 }] }), "tr");
    expect(html).toContain("Bağlantılar"); expect(html).toContain("Doğrudan");
    expect(html).toContain("En kısa gecikme"); expect(html).not.toContain("127.0.0.1");
  });
  it("names servers by role, separates them from people and counts only people", () => {
    const sibling = peer("b", ["direct"], { accountId: "a".repeat(64), deviceId: "f".repeat(64),
      deviceGeneration: 1, isSibling: true, kind: "own_device" });
    const friend = peer("c", ["direct"], { accountId: "f".repeat(64), kind: "person", displayName: "sam" });
    const mailbox = peer("d", ["relayed"], { kind: "mailbox" });
    const mirror = peer("e", ["relayed"], { kind: "mirror", accountId: "9".repeat(64),
      mirrorSpaceName: "Book club" });
    const data = snapshot({ peers: [sibling, friend, mailbox, mirror] });
    const groups = connectedPeerGroups(data);
    expect(groups.people.map((row) => row.kind)).toEqual(["own_device", "person"]);
    expect(groups.servers.map((row) => row.kind)).toEqual(["mailbox", "mirror"]);
    const names = connectedPeerNames(data, en, (accountId) => accountId === "f".repeat(64) ? "sam" : null);
    expect([...names.values()]).toEqual([en.otherDevice(null), "sam", en.connectedServerMailbox,
      en.connectedServerMirror("Book club")]);
    expect(connectedPeersMap(data, en, names).nodes.map((node) => node.kind))
      .toEqual(["self", "device", "peer", "server", "server"]);
    const html = render(data);
    expect(html).toContain(en.connectedCount(2, false));
    expect(html).toContain(en.connectedServersTitle);
    expect(html).toContain(en.connectedServerMirror("Book club"));
    expect(html).not.toContain(en.connectedOtherPeer(1));
  });
  it("names a friend by their name and numbers the peers it cannot name, so labels fit", () => {
    const friend = { ...peer("e", ["direct"]), accountId: "f".repeat(64) };
    const data = snapshot({ peers: [peer("c", ["direct"]), friend, peer("d", ["relayed"])] });
    const names = connectedPeerNames(data, en,
      (accountId) => accountId === "f".repeat(64) ? "sam" : null);
    expect([...names.values()]).toEqual(["Other 1", "sam", "Other 2"]);
    expect(connectedPeersMap(data, en, names).nodes.map((node) => node.label))
      .toEqual(["This device", "Other 1", "sam", "Other 2"]);
  });
});
