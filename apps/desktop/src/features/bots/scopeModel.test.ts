import { describe, expect, it } from "vitest";

import type { McpStatus, McpTarget } from "../../bridge/localBotMcpBridge";
import {
  addTargets, chipLabel, directoryFor, fixedTarget, kindsFor, pickGroups, removeTarget, sameScope, toSwitches,
  withScope, type ChipWords, type ScopeDirectory,
} from "./scopeModel";

const words: ChipWords = {
  allSpaces: "All Spaces",
  allDms: "All DMs",
  owner: "The owner (you)",
  dmWith: (name) => `DM with ${name}`,
  channelIn: (channel, space) => `#${channel} in ${space}`,
  roleIn: (role, space) => `${role} in ${space}`,
};

const directory: ScopeDirectory = {
  spaces: [{
    id: "aa", name: "Garden",
    channels: [{ id: "c1", name: "general" }, { id: "c2", name: "private" }],
    roles: [{ id: "r1", name: "Mods" }],
  }],
  people: [{ account: "b1", name: "Alice" }],
};

const space: McpTarget = { kind: "space", space: "aa" };
const hidden: McpTarget = { kind: "channel", space: "aa", channel: "c2" };

describe("chip labels", () => {
  it("name each kind of target", () => {
    const label = (target: McpTarget) => chipLabel(target, directory, words);
    expect(label({ kind: "all_spaces" })).toBe("All Spaces");
    expect(label({ kind: "all_dms" })).toBe("All DMs");
    expect(label({ kind: "owner" })).toBe("The owner (you)");
    expect(label(space)).toBe("Garden");
    expect(label(hidden)).toBe("#private in Garden");
    expect(label({ kind: "role", space: "aa", role: "r1" })).toBe("Mods in Garden");
    expect(label({ kind: "person", account: "b1" })).toBe("Alice");
    expect(label({ kind: "dm", account: "b1" })).toBe("DM with Alice");
  });

  it("fall back to a short id for a name the app does not know", () => {
    const long = "f".repeat(64);
    expect(chipLabel({ kind: "space", space: long }, directory, words)).toBe("fffffff…fffff");
    expect(chipLabel({ kind: "person", account: "zz" }, directory, words)).toBe("zz");
    expect(chipLabel({ kind: "channel", space: "aa", channel: "zz" }, directory, words))
      .toBe("#zz in Garden");
  });
});

describe("editing a scope", () => {
  it("adds each target once and removes by identity", () => {
    const list = addTargets([space], [space, hidden, hidden]);
    expect(list).toEqual([space, hidden]);
    expect(removeTarget(list, { kind: "space", space: "aa" })).toEqual([hidden]);
    expect(removeTarget(list, { kind: "space", space: "bb" })).toEqual(list);
  });

  it("compares scopes without regard to order", () => {
    expect(sameScope(
      { include: [space, hidden], exclude: [] }, { include: [hidden, space], exclude: [] },
    )).toBe(true);
    expect(sameScope(
      { include: [space], exclude: [hidden] }, { include: [space], exclude: [] },
    )).toBe(false);
  });

  it("offers the owner's DMs only DM kinds", () => {
    expect(kindsFor("owner_read")).toEqual(["all_dms", "dm", "person"]);
    expect(kindsFor("read")).toContain("channel");
    expect(fixedTarget("owner")).toEqual({ kind: "owner" });
    expect(fixedTarget("space")).toBeNull();
  });

  it("lists channels and roles per Space and people flat", () => {
    const channels = pickGroups("channel", directory);
    expect(channels).toHaveLength(1);
    expect(channels[0].space).toBe("Garden");
    expect(channels[0].options.map((option) => option.label)).toEqual(["#general", "#private"]);
    expect(pickGroups("dm", directory)[0].options[0].target).toEqual({ kind: "dm", account: "b1" });
    expect(pickGroups("all_dms", directory)).toEqual([]);
  });
});

describe("the switches sent to save", () => {
  const empty = { include: [], exclude: [] };
  const status = {
    settings: {
      history_days: 7, all_channels: true, extra_channels: [], approval_destructive: true,
      grants: {
        read: { include: [space], exclude: [hidden] }, wake: empty, send: empty, send_file: empty,
        yapps: empty, create_yapp: empty, owner_read: empty, owner_reply: empty,
      },
      wake_mentions_only: true, file_folders: ["/a"], owner_account: "o",
      owner_reply_ask_first: true, create_yapp_ask_first: false,
    },
  } as unknown as McpStatus;

  it("carry every setting as it is, with one change on top", () => {
    expect(toSwitches(status, {})).toEqual({
      grants: status.settings.grants, wakeMentionsOnly: true, historyDays: 7, allChannels: true,
      approvalDestructive: true, fileFolders: ["/a"], ownerReplyAskFirst: true,
      createYappAskFirst: false, ownerAccount: "o",
    });
    expect(toSwitches(status, { historyDays: null }).historyDays).toBeNull();
  });

  it("replace one permission's scope and leave the rest", () => {
    const scope = { include: [{ kind: "all_dms" } as const], exclude: [] };
    const grants = withScope(status, "send", scope);
    expect(grants.send).toEqual(scope);
    expect(grants.read).toBe(status.settings.grants.read);
  });
});

describe("what a permission can name", () => {
  const owners = [{ account: "f1", name: "Deniz" }];
  it("names the bot's own Spaces and friends for the bot's permissions", () => {
    for (const grant of ["read", "wake", "send", "send_file", "yapps", "create_yapp"] as const) {
      expect(directoryFor(grant, directory, owners)).toBe(directory);
    }
  });

  it("names only the person's own friends for their own DMs", () => {
    for (const grant of ["owner_read", "owner_reply"] as const) {
      expect(directoryFor(grant, directory, owners)).toEqual({ spaces: [], people: owners });
    }
  });
});
