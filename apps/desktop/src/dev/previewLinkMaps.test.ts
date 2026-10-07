import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createScopedBackend,
  previewIds,
  type PreviewHost,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { scopedSpacePresence } from "../bridge/scopedPresenceBridge";
import { scopedListSpaces, scopedSpaceMembersPage } from "../bridge/scopedSpacesBridge";
import { scopedVoiceParticipants } from "../bridge/scopedVoiceBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const LOCAL = previewIds.localAccountId;
const TOKYO = previewIds.space("tokyo");
const TOKYO_LOUNGE = previewIds.channel("tokyo", "lounge");
const FIFTY = previewIds.space("link-map-fifty");

/** Puts the scenario's scoped backend behind the mocked `invoke`; `emitted` holds what it tells the app. */
function installScenario(scenario: PreviewScenarioName) {
  const emitted: { event: string; payload: unknown }[] = [];
  const host: PreviewHost = {
    emit: (event, payload) => {
      emitted.push({ event, payload });
    },
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: () => undefined,
  };
  const backend = createScopedBackend(buildPreviewWorld(scenario), host);
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  return { backend, emitted };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the link-map preview worlds", () => {
  it("script a mixed Tokyo Crew: direct, relayed, online without a session, offline", async () => {
    installScenario("link-map-mixed");
    const { members, sharing } = await scopedSpacePresence(TOKYO);
    const of = (key: string) => members.find((member) => member.accountId === previewIds.account(key));
    expect(sharing).toBe(true);
    expect(of("deniz")).toMatchObject({ online: true, link: null });
    expect(of("aiko")).toMatchObject({ online: true, link: { path: "direct", rttMs: 37 } });
    expect(of("kenji")?.link).toEqual({ path: "direct", rttMs: 15 });
    expect(of("elif")?.link).toEqual({ path: "direct", rttMs: 78 });
    expect(of("sofia")?.link).toEqual({ path: "relayed", rttMs: 140 });
    expect(of("mert")).toMatchObject({ online: true, link: null });
    expect(of("noah")).toMatchObject({ online: false, link: null });
    expect(of("noah")?.lastSeenMs).toEqual(expect.any(Number));
    // Scripted, so it does not depend on this device's voice join.
    expect(buildPreviewWorld("link-map-mixed").defaultRoute).toContain(TOKYO);
  });

  it("leave nobody but this device reachable in an alone Tokyo Crew", async () => {
    installScenario("link-map-alone");
    const { members } = await scopedSpacePresence(TOKYO);
    for (const member of members) {
      if (member.accountId === LOCAL) expect(member.online).toBe(true);
      else expect(member).toMatchObject({ online: false, link: null });
    }
  });

  it("add Fifty Friends: 50 members, 12 direct, 4 relayed, 18 online without a session, 15 offline", async () => {
    installScenario("link-map-crowd");
    const { spaces } = await scopedListSpaces();
    expect(spaces.map((space) => space.name)).toContain("Fifty Friends");
    const roster = await scopedSpaceMembersPage(FIFTY, null, 500);
    expect(roster.members).toHaveLength(50);
    const { members } = await scopedSpacePresence(FIFTY);
    expect(members).toHaveLength(50);
    const others = members.filter((member) => member.accountId !== LOCAL);
    expect(others.filter((member) => member.link?.path === "direct")).toHaveLength(12);
    expect(others.filter((member) => member.link?.path === "relayed")).toHaveLength(4);
    expect(others.filter((member) => member.online && member.link === null)).toHaveLength(18);
    expect(others.filter((member) => !member.online)).toHaveLength(15);
    expect(buildPreviewWorld("link-map-crowd").defaultRoute).toContain(FIFTY);
  });

  it("name Fifty Friends' members: friends by their names, five by an id prefix", () => {
    const contacts = buildPreviewWorld("link-map-crowd").snapshot.account;
    if (contacts.state !== "ready") throw new Error("the account is not ready");
    const names = contacts.contacts.map((contact) => contact.profile?.displayName);
    expect(names).toContain("Maximilian-Alexander Featherstonehaugh");
    expect(names).toContain("Zeynep \u00c7elik");
  });

  it("put this account's laptop in the Lounge, as a second device of the reader", async () => {
    installScenario("link-map-voice");
    const { participants } = await scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE);
    const own = participants.filter((participant) => participant.accountId === LOCAL);
    expect(own).toHaveLength(2);
    expect(own.filter((participant) => participant.isLocal)).toHaveLength(1);
    const laptop = own.find((participant) => !participant.isLocal);
    expect(laptop?.deviceId).not.toBe(previewIds.localDeviceId);
    expect(laptop?.link).toMatchObject({ state: "connected", path: "relayed" });
    // The account is one row in the Space's presence, whatever its devices do.
    const { members } = await scopedSpacePresence(TOKYO);
    expect(members.filter((member) => member.accountId === LOCAL)).toHaveLength(1);
    expect(members.find((member) => member.accountId === LOCAL)?.link).toBeNull();
  });
});

describe("the scripted presence moves on command", () => {
  it("takes a member offline, or gives it another link, and tells the app", async () => {
    const { backend, emitted } = installScenario("link-map-mixed");
    const kenji = previewIds.account("kenji");
    const linkOf = async () =>
      (await scopedSpacePresence(TOKYO)).members.find((member) => member.accountId === kenji);
    expect(await linkOf()).toMatchObject({ online: true, link: { path: "direct", rttMs: 15 } });

    await backend.invoke("preview_set_member_presence", { spaceId: TOKYO, accountId: kenji, online: false });
    expect(await linkOf()).toMatchObject({ online: false, link: null });
    expect(JSON.stringify(emitted)).toContain("spacePresence");

    await backend.invoke("preview_set_member_presence", {
      spaceId: TOKYO,
      accountId: kenji,
      online: true,
      link: { path: "relayed", rttMs: 210 },
    });
    expect(await linkOf()).toMatchObject({ online: true, link: { path: "relayed", rttMs: 210 } });
  });

  it("refuses a Space whose presence is derived", async () => {
    const { backend } = installScenario("default");
    await expect(
      backend.invoke("preview_set_member_presence", { spaceId: TOKYO, accountId: previewIds.account("aiko"), online: false }),
    ).rejects.toBeDefined();
  });
});
