import { describe, expect, it } from "vitest";

import {
  createScopedSpaceQueryStore,
  MAX_SCOPED_QUERY_ENTRIES,
  type ScopedChannelAccessEntry,
  type ScopedSpaceListEntry,
  type ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";

function readyList(spaces: ScopedSpaceListEntry["spaces"] = []): ScopedSpaceListEntry {
  return { kind: "spaceList", status: "ready", spaces, syncing: [], requestGeneration: 1, errorCode: null };
}

describe("createScopedSpaceQueryStore", () => {
  it("starts empty", () => {
    const store = createScopedSpaceQueryStore();
    expect(store.getState()).toMatchObject({ accountId: null, entries: {}, order: [] });
  });

  it("replace writes an entry and appends its key to order", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    expect(store.getState().entries.spaceList).toEqual(readyList());
    expect(store.getState().order).toEqual(["spaceList"]);
  });

  it("replace moves an already-present key to the end of order rather than duplicating it", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("a", readyList());
    store.getState().replace("b", readyList());
    store.getState().replace("a", readyList());
    expect(store.getState().order).toEqual(["b", "a"]);
  });

  it("remove deletes the entry and its order slot, and is a no-op for an unknown key", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("a", readyList());
    store.getState().remove("a");
    expect(store.getState().entries).toEqual({});
    expect(store.getState().order).toEqual([]);

    const before = store.getState();
    store.getState().remove("missing");
    expect(store.getState()).toBe(before);
  });

  it("activateAccount resets entries on a real switch and is a no-op for the same account", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().activateAccount("account-a");
    expect(store.getState().entries.spaceList).toBeDefined();

    store.getState().activateAccount("account-b");
    expect(store.getState().entries).toEqual({});
    expect(store.getState().accountId).toBe("account-b");
  });

  it("reset clears the account and every entry", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().reset();
    expect(store.getState()).toMatchObject({ accountId: null, entries: {}, order: [] });
  });

  it("bounds total entries, evicting the least-recently-replaced key first", () => {
    const store = createScopedSpaceQueryStore();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      store.getState().replace(`key-${index}`, readyList());
    }
    expect(Object.keys(store.getState().entries)).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
    expect(store.getState().entries["key-0"]).toBeUndefined();
    expect(store.getState().entries[`key-${MAX_SCOPED_QUERY_ENTRIES}`]).toBeDefined();
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });

  // ADR 0055 plan slice S36b.
  it("holds a Space's roles like any other entry, and drops them on an account switch", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const roles: ScopedSpaceRolesEntry = {
      kind: "roles",
      spaceId: "space",
      status: "ready",
      roles: [
        {
          roleId: "role",
          name: "Moderators",
          permissions: ["kick"],
          color: null,
          badge: null,
          hoist: false,
          memberCount: 1,
        },
      ],
      requestGeneration: 1,
      errorCode: null,
    };
    store.getState().replace("roles:space", roles);
    expect(store.getState().entries["roles:space"]).toEqual(roles);

    store.getState().activateAccount("account-b");
    expect(store.getState().entries["roles:space"]).toBeUndefined();
  });

  // ADR 0055 plan slice S36c.
  it("holds each channel's access list apart, and drops them on an account switch", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const access = (channelId: string): ScopedChannelAccessEntry => ({
      kind: "channelAccess",
      spaceId: "space",
      channelId,
      status: "ready",
      grants: [{ grantId: `grant-${channelId}`, grantee: { kind: "everyone" }, mode: "read_only" }],
      requestGeneration: 1,
      errorCode: null,
    });
    store.getState().replace("channelAccess:space:news", access("news"));
    store.getState().replace("channelAccess:space:staff", access("staff"));
    expect(store.getState().entries["channelAccess:space:news"]).toEqual(access("news"));
    expect(store.getState().entries["channelAccess:space:staff"]).toEqual(access("staff"));

    store.getState().activateAccount("account-b");
    expect(store.getState().entries).toEqual({});
  });

  it("touching an existing key does not count twice against the bound", () => {
    const store = createScopedSpaceQueryStore();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES; index += 1) {
      store.getState().replace(`key-${index}`, readyList());
    }
    store.getState().replace("key-0", readyList([]));
    expect(Object.keys(store.getState().entries)).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
    expect(store.getState().entries["key-0"]).toBeDefined();
  });

  it("keeps the Space list while prefetch writes more than the cache bound", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 20; index += 1) {
      store.getState().replace(`channels:${index}`, readyList());
    }
    expect(store.getState().entries.spaceList).toBeDefined();
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });

  it("keeps a visible query until its last reader releases it", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const first = store.getState().retain("account-a", "visible");
    const second = store.getState().retain("account-a", "visible");
    store.getState().replace("visible", readyList());
    first();
    first();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      store.getState().replace(`prefetch-${index}`, readyList());
    }
    expect(store.getState().entries.visible).toBeDefined();
    second();
    store.getState().replace("next", readyList());
    expect(store.getState().entries.visible).toBeUndefined();
  });

  it("does not apply an old account's visible leases to the new account", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const release = store.getState().retain("account-a", "visible");
    store.getState().activateAccount("account-b");
    store.getState().replace("visible", readyList());
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES; index += 1) {
      store.getState().replace(`prefetch-${index}`, readyList());
    }
    expect(store.getState().entries.visible).toBeUndefined();
    release();
  });

  it("allows visible keys to exceed the cache target rather than evicting an on-screen query", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const releases: (() => void)[] = [];
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      const key = `visible-${index}`;
      releases.push(store.getState().retain("account-a", key));
      store.getState().replace(key, readyList());
    }
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES + 1);
    releases.forEach((release) => release());
    store.getState().replace("next", readyList());
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });
});
