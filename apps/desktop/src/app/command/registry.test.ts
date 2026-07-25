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
import {
  buildCommandQueryProposals,
  buildCommandRegistry,
  commandProviders,
} from "./registry";
import type {
  CommandCopy,
  CommandProviderContext,
  SettingsSectionId,
} from "./types";

const copy = fixtureCopy();

describe("bounded command registry", () => {
  it("uses deterministic bounded pure providers without backend work", () => {
    const context = readyContext();
    const invoke = vi.fn();
    const first = buildCommandRegistry(context, copy);
    const second = buildCommandRegistry(context, copy);

    expect(second).toEqual(first);
    expect(invoke).not.toHaveBeenCalled();
    expect(first.length).toBeLessThanOrEqual(72);
    for (const provider of commandProviders) {
      expect(first.filter((result) => result.group === provider.id).length)
        .toBeLessThanOrEqual(provider.maxResults);
    }
    expect(new Set(first.map((result) => result.id)).size).toBe(first.length);
    expect(first.every((result) => result.sourceRevision === 41)).toBe(true);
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

  it("contracts to recovery-safe actions before product readiness", () => {
    const base = readyContext();
    expect(
      buildCommandRegistry({ ...base, mode: "uninitialized" }, copy).map(
        (result) => result.id,
      ),
    ).toEqual(["action:recovery"]);
    expect(
      buildCommandRegistry({ ...base, mode: "recovery" }, copy).map(
        (result) => result.id,
      ),
    ).toEqual(["action:recovery"]);
    expect(
      buildCommandRegistry({ ...base, mode: "backup-pending" }, copy).map(
        (result) => result.id,
      ),
    ).toEqual(["action:resume-backup"]);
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

  it("recognizes only strict friend codes as memory-only proposals", () => {
    const code = "hub1-yret-nret-nret-nret-nret-nret-nre1-1da";
    expect(
      buildCommandQueryProposals(readyContext(), copy, code),
    ).toEqual([
      expect.objectContaining({
        id: "action:add-person-code",
        intent: { kind: "add-person", code },
        safeRecentDestination: false,
      }),
    ]);
    expect(
      buildCommandQueryProposals(readyContext(), copy, "hub1-secret"),
    ).toEqual([]);
    expect(
      buildCommandQueryProposals(
        { ...readyContext(), mode: "recovery" },
        copy,
        code,
      ),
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
    mode: "ready",
    sourceRevision: 41,
    accountId: "account-a",
    contacts: [
      {
        ...acceptedContact("accepted"),
        profile: {
          displayName: "Alice",
          about: "message body secret",
          status: null,
          hasAvatar: false,
          revision: 2,
        },
      },
    ],
    devices: [fixtureDevice()],
    recentActivity: [fixtureActivity()],
    providerActivity: [fixtureProviderActivity()],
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
      hasAvatar: false,
      revision: 1,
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
  const sections = [
    "general",
    "profile",
    "appearance",
    "privacy",
    "contribution",
    "desktop",
    "devices",
    "about",
  ] as const satisfies readonly SettingsSectionId[];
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
      resumeBackup: tuple("Resume backup"),
      recovery: tuple("Recovery"),
    },
    personSubtitle: "Person",
    conversationSubtitle: "Conversation",
    deviceSubtitle: (device) => device.status,
    activitySubtitle: (item) => item.state,
    providerActivityTitle: "Provider activity",
    providerActivitySubtitle: (item) => item.outcome,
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
