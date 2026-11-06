import { describe, expect, it, vi } from "vitest";

import type { HubMenuEntry, HubMenuItem } from "../../shared/ui/primitive/menuModel";

import {
  isChannelListEmptySpace,
  scopedCategoryMenuEntries,
  scopedChannelMenuEntries,
} from "./scopedChannelMenu";

const LABELS = { edit: "Edit channel…", settings: "Channel settings", remove: "Delete channel…" };

function input(overrides: Partial<Parameters<typeof scopedChannelMenuEntries>[0]> = {}) {
  return {
    labels: LABELS,
    edit: vi.fn(),
    openSettings: vi.fn(),
    remove: vi.fn(),
    sync: null,
    moves: [
      { id: "move-up", label: "Move channel up", onSelect: vi.fn() },
      { id: "move-down", label: "Move channel down", onSelect: vi.fn() },
    ] satisfies HubMenuEntry[],
    ...overrides,
  };
}

function itemOf(entries: readonly HubMenuEntry[], id: string): HubMenuItem {
  const found = entries.find((entry) => entry.id === id);
  if (found === undefined || (found.kind !== undefined && found.kind !== "item")) {
    throw new Error(`no item ${id}`);
  }
  return found;
}

describe("scopedChannelMenuEntries", () => {
  it("offers Edit, the settings, the moves, then Delete behind a separator", () => {
    const entries = scopedChannelMenuEntries(input());
    expect(entries.map((entry) => entry.id)).toEqual([
      "edit",
      "settings",
      "move-up",
      "move-down",
      "before-delete",
      "delete",
    ]);
    expect(entries.find((entry) => entry.id === "before-delete")?.kind).toBe("separator");
  });

  it("labels its entries with the words it is given, in danger tone for the deletion alone", () => {
    const entries = scopedChannelMenuEntries(input());
    expect(itemOf(entries, "edit").label).toBe("Edit channel…");
    expect(itemOf(entries, "settings").label).toBe("Channel settings");
    expect(itemOf(entries, "delete").label).toBe("Delete channel…");
    expect(itemOf(entries, "delete").tone).toBe("danger");
    expect(itemOf(entries, "edit").tone).toBeUndefined();
  });

  it("runs each entry's own action", () => {
    const given = input();
    const entries = scopedChannelMenuEntries(given);
    void itemOf(entries, "edit").onSelect();
    void itemOf(entries, "settings").onSelect();
    void itemOf(entries, "delete").onSelect();
    expect(given.edit).toHaveBeenCalledTimes(1);
    expect(given.openSettings).toHaveBeenCalledTimes(1);
    expect(given.remove).toHaveBeenCalledTimes(1);
  });

  it("keeps the deletion last even without moves", () => {
    const entries = scopedChannelMenuEntries(input({ moves: [] }));
    expect(entries.map((entry) => entry.id)).toEqual(["edit", "settings", "before-delete", "delete"]);
  });
});

describe("scopedChannelMenuEntries sync entry", () => {
  it("offers Sync with category after the settings only when it is given", () => {
    const run = vi.fn();
    const entries = scopedChannelMenuEntries(input({ sync: { label: "Sync with category", run } }));
    expect(entries.map((entry) => entry.id)).toEqual([
      "edit",
      "settings",
      "sync-permissions",
      "move-up",
      "move-down",
      "before-delete",
      "delete",
    ]);
    void itemOf(entries, "sync-permissions").onSelect();
    expect(run).toHaveBeenCalledTimes(1);
  });
});

const CATEGORY_LABELS = {
  rename: "Rename category…",
  createHere: "Create channel here",
  collapse: "Collapse",
  expand: "Expand",
  permissions: "Permissions…",
  remove: "Delete category…",
};

function categoryInput(overrides: Partial<Parameters<typeof scopedCategoryMenuEntries>[0]> = {}) {
  return {
    labels: CATEGORY_LABELS,
    open: true,
    canManageRoles: true,
    rename: vi.fn(),
    createHere: vi.fn(),
    toggle: vi.fn(),
    openPermissions: vi.fn(),
    remove: vi.fn(),
    ...overrides,
  };
}

describe("scopedCategoryMenuEntries", () => {
  it("offers Rename, Create here, Collapse, Permissions, then Delete behind a separator", () => {
    const entries = scopedCategoryMenuEntries(categoryInput());
    expect(entries.map((entry) => entry.id)).toEqual([
      "rename",
      "create-here",
      "toggle",
      "permissions",
      "before-delete",
      "delete",
    ]);
    expect(itemOf(entries, "toggle").label).toBe("Collapse");
    expect(itemOf(entries, "delete").tone).toBe("danger");
  });

  it("offers Expand on a closed category and no Permissions to one who cannot manage roles", () => {
    const entries = scopedCategoryMenuEntries(categoryInput({ open: false, canManageRoles: false }));
    expect(itemOf(entries, "toggle").label).toBe("Expand");
    expect(entries.some((entry) => entry.id === "permissions")).toBe(false);
  });

  it("runs each entry's own action", () => {
    const given = categoryInput();
    const entries = scopedCategoryMenuEntries(given);
    for (const id of ["rename", "create-here", "toggle", "permissions", "delete"]) {
      void itemOf(entries, id).onSelect();
    }
    expect(given.rename).toHaveBeenCalledTimes(1);
    expect(given.createHere).toHaveBeenCalledTimes(1);
    expect(given.toggle).toHaveBeenCalledTimes(1);
    expect(given.openPermissions).toHaveBeenCalledTimes(1);
    expect(given.remove).toHaveBeenCalledTimes(1);
  });
});

describe("isChannelListEmptySpace", () => {
  function node(scope: string, part: string) {
    const attributes: Record<string, string> = { "data-scope": scope, "data-part": part };
    return { getAttribute: (name: string) => attributes[name] ?? null };
  }
  const list = node("channel-list", "root");

  it("takes the list's own box and a category's, where no row or header is", () => {
    expect(isChannelListEmptySpace(list, list)).toBe(true);
    expect(isChannelListEmptySpace(node("channel-list", "category"), list)).toBe(true);
  });

  it("leaves a row, a header, a button and the list's other parts to their own menus", () => {
    expect(isChannelListEmptySpace(node("channel-row", "link"), list)).toBe(false);
    expect(isChannelListEmptySpace(node("channel-row", "root"), list)).toBe(false);
    expect(isChannelListEmptySpace(node("disclosure", "trigger"), list)).toBe(false);
    expect(isChannelListEmptySpace(node("channel-list", "category-tool"), list)).toBe(false);
    expect(isChannelListEmptySpace(node("channel-list", "category-label"), list)).toBe(false);
    expect(isChannelListEmptySpace(node("button", "root"), list)).toBe(false);
  });

  it("takes nothing from a click with no element under it", () => {
    expect(isChannelListEmptySpace(null, list)).toBe(false);
  });
});
