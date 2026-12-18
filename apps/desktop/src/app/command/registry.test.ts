import { describe, expect, it, vi } from "vitest";

import type {
  ActivityItemSnapshot,
  ContactSnapshot,
  ContentProviderActivitySnapshot,
  DeviceSnapshot,
} from "../../bridge/backend";
import { rankCommandResults } from "./rank";
import {
  commandRecentsKey,
  readCommandRecents,
  recordCommandRecent,
} from "./recents";
import { buildCommandQueryProposals, buildCommandRegistry } from "./registry";
import { productSettingsSections } from "../router/routeDescriptors";
import type {
  CommandCopy,
  CommandProviderContext,
  SettingsSectionId,
} from "./types";

const copy = fixtureCopy();

describe("bounded command registry", () => {
  it("uses deterministic pure providers without backend work", () => {
    const context = readyContext();
    const invoke = vi.fn();
    const first = buildCommandRegistry(context, copy);
    const second = buildCommandRegistry(context, copy);

    expect(second).toEqual(first);
    expect(invoke).not.toHaveBeenCalled();
    expect(new Set(first.map((result) => result.id)).size).toBe(first.length);
    expect(first.every((result) => result.sourceRevision === 41)).toBe(true);
  });

  it("finds any member Space by name, however many there are (limits apply after ranking)", () => {
    const spaces = Array.from({ length: 500 }, (_, index) => ({
      spaceId: `space-${String(index).padStart(3, "0")}`,
      name: `Place ${index}`,
    }));
    spaces.push({ spaceId: "zz-last-by-id", name: "Film Club" });
    const results = buildCommandRegistry({ ...readyContext(), spaces }, copy);
    expect(rankCommandResults(results, "Film Club", [])[0]?.id).toBe("space:zz-last-by-id");
    expect(rankCommandResults(results, "Place", []).length).toBeLessThanOrEqual(30);
  });

  it("hides pending, ignored, and blocked contacts from default search", () => {
    const contacts: ContactSnapshot[] = [
      acceptedContact("accepted"),
      ...(["pending", "ignored", "blocked"] as const).map((state) => ({
        ...acceptedContact(state),
        state,
      })),
    ];
    const results = buildCommandRegistry(
      { ...readyContext(), contacts },
      copy,
    );

    expect(results.filter((result) => result.group === "people")).toHaveLength(1);
    expect(results.filter((result) => result.group === "messages")).toHaveLength(1);
    expect(JSON.stringify(results)).not.toContain("pending-secret");
    expect(JSON.stringify(results)).not.toContain("ignored-secret");
    expect(JSON.stringify(results)).not.toContain("blocked-secret");
  });

  it("searches loaded safe Activity metadata only", () => {
    const results = buildCommandRegistry(readyContext(), copy);
    const activity = results.filter((result) => result.group === "activity");
    expect(activity.map((result) => result.id)).toEqual([
      "activity:delivery-1",
      "activity:provider:7",
    ]);
    expect(JSON.stringify(activity)).not.toContain("message body secret");
    expect(JSON.stringify(activity)).not.toContain("packet payload secret");
  });

  it("offers every settings section the navigator shows, and the shortcuts dialog", () => {
    const results = buildCommandRegistry(readyContext(), copy);
    const sections = results.filter((result) => result.group === "settings").map((result) => result.id);
    expect(sections).toEqual(expect.arrayContaining(["settings:language", "settings:voice", "settings:mailbox"]));
    expect(sections).not.toContain("settings:general");
    expect(sections).not.toContain("settings:desktop");
    expect(results.find((result) => result.id === "action:shortcuts")?.intent).toEqual({ kind: "open-shortcuts" });
  });

  it("lists member Spaces and the experiences not on screen", () => {
    const results = buildCommandRegistry(
      { ...readyContext(), spaces: [{ spaceId: "tokyo", name: "Tokyo Crew" }] },
      copy,
    );
    expect(results.find((result) => result.id === "space:tokyo")?.intent).toEqual({ kind: "open-space", spaceId: "tokyo" });
    const experiences = results.filter((result) => result.group === "appearance");
    expect(experiences).toHaveLength(6);
    expect(experiences.some((result) => result.id === "appearance:sky")).toBe(false);
  });

  it("recognizes strict friend codes and invites as memory-only proposals", () => {
    for (const [text, code] of [
      ["hubfriend1:Abc_123", "hubfriend1:Abc_123"],
      [" 4xh2k 9mq7r ", "4XH2K-9MQ7R"],
      ["yappers:aaaqeayeaudaocajbifqydiob4", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4"],
      ["https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4", "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4"],
    ] as const) {
      expect(
        buildCommandQueryProposals(readyContext(), copy, text),
      ).toEqual([
        expect.objectContaining({
          id: "action:add-person-code",
          intent: { kind: "add-person", code },
          safeRecentDestination: false,
        }),
      ]);
    }
    expect(
      buildCommandQueryProposals(readyContext(), copy, "hub1"),
    ).toEqual([]);
  });
});

describe("command ranking", () => {
  it("ranks exact, prefix, recent, keyword, and id matches stably", () => {
    const results = buildCommandRegistry(readyContext(), copy);
    expect(rankCommandResults(results, "Messages", [])[0]?.id).toBe(
      "place:messages",
    );
    expect(rankCommandResults(results, "Alice", [])[0]?.id).toBe(
      "message:accepted",
    );
    expect(
      rankCommandResults(results, "", [
        { destinationId: "settings:privacy", usedAtMs: 10 },
      ])[0]?.id,
    ).toBe("settings:privacy");
    expect(rankCommandResults(results, "delivery-1", [])[0]?.id).toBe(
      "activity:delivery-1",
    );
    expect(rankCommandResults(results, "no-match", [])).toEqual([]);
    expect(rankCommandResults([...results, ...results], "", [], 999)).toHaveLength(
      30,
    );
  });
});

describe("safe command recents", () => {
  it("persists only account-scoped versioned destination ids and timestamps", () => {
    const storage = new MemoryStorage();
    recordCommandRecent(storage, "account-a", "place:people", 1_000);
    recordCommandRecent(storage, "account-a", "message:accepted", 1_100);

    expect(readCommandRecents(storage, "account-a", 1_200)).toEqual([
      { destinationId: "message:accepted", usedAtMs: 1_100 },
      { destinationId: "place:people", usedAtMs: 1_000 },
    ]);
    expect(readCommandRecents(storage, "account-b", 1_200)).toEqual([]);
    expect(storage.getItem(commandRecentsKey("account-a"))).toContain(
      '"version":1',
    );
  });

  it("rejects query, friend code, seed, body, packet, and malformed ids", () => {
    const storage = new MemoryStorage();
    const forbidden = [
      "query:alice",
      "friend-code:hub1-secret",
      "seed:word-word-word",
      "body:message-secret",
      "packet-payload:ciphertext",
      "place:people\nseed",
      `message:${"a".repeat(181)}`,
    ];
    for (const value of forbidden) {
      recordCommandRecent(storage, "account-a", value, 1_000);
    }
    expect(readCommandRecents(storage, "account-a", 1_100)).toEqual([]);
    expect(storage.getItem(commandRecentsKey("account-a"))).toBeNull();
  });
});

function readyContext(): CommandProviderContext {
  return {
    sourceRevision: 41,
    accountId: "account-a",
    contacts: [
      {
        ...acceptedContact("accepted"),
        profile: {
          displayName: "Alice",
          about: "message body secret",
          status: null,
          hasAvatar: false, photoHash: null, banner: null,
          revision: 2,
          automated: false,
        },
      },
    ],
    devices: [fixtureDevice()],
    deviceName: (device) => `Device ${device.deviceId}`,
    recentActivity: [fixtureActivity()],
    providerActivity: [fixtureProviderActivity()],
    spaces: [],
    channels: [],
    voice: null,
    appearance: {
      current: "sky",
      names: { sky: "Open Sky", night: "Night Transit", lens: "Aperture", horizon: "Horizon", pixel: "Pixel City", relay: "Relay", terminal: "Threshold" },
    },
  };
}

function acceptedContact(accountId: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: {
      displayName: accountId === "accepted" ? "Alice" : `${accountId}-secret`,
      about: null,
      status: null,
      hasAvatar: false, photoHash: null, banner: null,
      revision: 1,
      automated: false,
    },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

function fixtureDevice(): DeviceSnapshot {
  return {
    deviceId: "device-a",
    deviceGeneration: 3,
    status: "active",
    isLocal: true,
    irohEndpointId: null,
    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
  };
}

function fixtureActivity(): ActivityItemSnapshot {
  return {
    deliveryId: "delivery-1",
    packetId: "packet-1",
    localDeviceId: "device-a",
    localDeviceGeneration: 3,
    direction: "outgoing",
    peerAccountId: "accepted",
    deliveryRevision: 1,
    packetKind: "generic",
    contentType: "text/plain",
    byteCount: 24,
    createdAtMs: 1,
    state: "pending",
    localDelivery: null,
    issue: { reason: "none", source: "unknown", retryAvailable: false, cancelAvailable: false,
      needsUserAction: false, recovery: "none" },
  };
}

function fixtureProviderActivity(): ContentProviderActivitySnapshot {
  return {
    sequence: 7,
    occurredAtMs: 1,
    direction: "inbound",
    outcome: "accepted",
    byteCount: 24,
    contentIdPrefix: "content",
    ciphertextHashPrefix: "cipher",
    endpointIdPrefix: "endpoint",
    authorizedPeerAccountId: "accepted",
  };
}

function fixtureCopy(): CommandCopy {
  const tuple = (title: string) =>
    [title, `${title} subtitle`, title.toLocaleLowerCase("en")] as const;
  const sections: readonly SettingsSectionId[] = productSettingsSections;
  return {
    places: {
      home: tuple("Home"),
      people: tuple("People"),
      messages: tuple("Messages"),
      devices: tuple("Devices"),
      activity: tuple("Activity"),
      settings: tuple("Settings"),
    },
    settings: sections.reduce<Partial<CommandCopy["settings"]>>(
      (result, section) => {
        result[section] = tuple(section);
        return result;
      },
      {},
    ) as CommandCopy["settings"],
    actions: {
      addPerson: tuple("Add a person"),
      addPersonCode: tuple("Add using code"),
      shortcuts: tuple("Keyboard shortcuts"),
    },
    personSubtitle: "Person",
    conversationSubtitle: "Conversation",
    deviceSubtitle: (device) => device.status,
    activitySubtitle: (item) => item.state,
    providerActivityTitle: "Provider activity",
    providerActivitySubtitle: (item) => item.outcome,
    spaceSubtitle: "Space",
    channelSubtitle: (spaceName) => spaceName,
    voice: {
      join: (channel) => `Join ${channel}`,
      joinSubtitle: (spaceName) => spaceName,
      leave: "Leave voice",
      mute: "Mute",
      unmute: "Unmute",
      sessionSubtitle: "Voice",
      keywords: ["voice"],
    },
    appearance: {
      switchTo: (experience) => `Switch to ${experience}`,
      subtitle: "Experience",
      keywords: ["theme"],
    },
  };
}

class MemoryStorage implements Storage {
  private readonly values = new Map<string, string>();
  get length() {
    return this.values.size;
  }
  clear() {
    this.values.clear();
  }
  getItem(key: string) {
    return this.values.get(key) ?? null;
  }
  key(index: number) {
    return [...this.values.keys()][index] ?? null;
  }
  removeItem(key: string) {
    this.values.delete(key);
  }
  setItem(key: string, value: string) {
    this.values.set(key, value);
  }
}
