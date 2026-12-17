import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AppSnapshot, DeviceSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { UnusedDevicesStrip } from "./UnusedDevicesStrip";

vi.mock("./StageFrame", () => ({ useStageNotices: () => undefined }));

const ACCOUNT = "a".repeat(64);

function device(deviceId: string, extra: Partial<DeviceSnapshot> = {}): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration: 1,
    status: "active",
    isLocal: false,
    irohEndpointId: null,
    name: null,
    platform: null,
    addedAtMs: null,
    lastActiveAtMs: null,
    unused: false,
    unseenSinceRestore: false,
    inactive: false,
    ...extra,
  };
}

function draw(devices: DeviceSnapshot[]): string {
  canonicalStore.setState({
    loadState: {
      kind: "ready",
      snapshot: {
        revision: 1,
        account: {
          state: "ready",
          accountId: ACCOUNT,
          isAdmin: true,
          devices: { manifestId: "c".repeat(64), items: devices },
        },
      } as unknown as AppSnapshot,
    },
    revision: 1,
  });
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <MemoryRouter>
        <UnusedDevicesStrip accountId={ACCOUNT} inline />
      </MemoryRouter>
    </I18nProvider>,
  );
}

beforeEach(() => {
  canonicalStore.setState({ loadState: { kind: "loading" }, revision: -1 });
  // SSR reads the store's construction snapshot; supply the fixture set in draw().
  vi.spyOn(canonicalStore, "getInitialState").mockImplementation(canonicalStore.getState);
});

afterEach(() => {
  vi.restoreAllMocks();
  canonicalStore.setState({ loadState: { kind: "loading" }, revision: -1 });
});

describe("#84 the unused-devices strip", () => {
  it("does not show for a restored device's sibling seen minutes ago or never seen", () => {
    expect(draw([
      device("local", { isLocal: true }),
      device("recent", { unused: false, unseenSinceRestore: true }),
      device("unknown", { unused: false, unseenSinceRestore: true }),
    ])).toBe("");
  });

  it("shows for a sibling unseen for at least 14 days", () => {
    const html = draw([
      device("local", { isLocal: true }),
      device("old", { unused: true, unseenSinceRestore: false, lastActiveAtMs: 1 }),
    ]);
    expect(html).toContain('data-scope="unused-devices"');
    expect(html).toContain("I still use it");
  });
});
