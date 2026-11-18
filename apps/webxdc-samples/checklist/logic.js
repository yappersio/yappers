// MIT License. Copyright (c) 2026 Yappers contributors.
//
// The checklist update engine. Every update is an operation, never a snapshot,
// so peers that receive operations in different orders converge on the same
// list. The DOM lives in app.js; this file is also what the Node convergence
// test drives.

export const VERSION = 1;

function numberOrZero(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function compareVersion(left, right) {
  if (left.at !== right.at) return left.at - right.at;
  if (left.by !== right.by) return left.by < right.by ? -1 : 1;
  if (left.op !== right.op) return left.op < right.op ? -1 : 1;
  return 0;
}

function stringOrEmpty(value) {
  return typeof value === "string" ? value : "";
}

// The host-verified sender when a Yappers host delivered the update, else the
// standard webxdc fallback the sender wrote into the payload. Display names are
// never trusted for identity; they are only shown next to the verified address.
export function updateSender(update) {
  const verified = update?.yappers?.sender?.addr;
  const payload = update?.payload ?? {};
  const info = update?.info ?? {};
  return {
    addr: typeof verified === "string" && verified ? verified : stringOrEmpty(payload.by),
    name:
      stringOrEmpty(payload.byName) ||
      stringOrEmpty(info.senderName) ||
      stringOrEmpty(info.sender),
  };
}

// A claimed display name is shown only beside the verified address, so a
// payload cannot make one person look like another.
export function displayName(name, addr) {
  const short = typeof addr === "string" ? addr.slice(0, 8) : "";
  if (name && short) return `${name} (${short})`;
  return name || short;
}

export function initialState() {
  return { items: {} };
}

export function reduce(state, update) {
  const payload = update?.payload ?? update;
  if (!payload || payload.v !== VERSION || typeof payload.id !== "string") {
    return state;
  }
  const id = payload.id.slice(0, 128);
  if (!id) return state;
  const sender = updateSender(update);
  if (!sender.addr) return state;
  const version = {
    at: numberOrZero(payload.at),
    by: sender.addr,
    op: stringOrEmpty(payload.op).slice(0, 128),
  };
  if (!version.op) return state;

  const item = state.items[id] ?? {
    id,
    text: "",
    add: null,
    check: null,
    removed: null,
  };
  let next = item;

  if (payload.kind === "add" && typeof payload.text === "string") {
    const text = payload.text.trim().slice(0, 500);
    if (text && (!item.add || compareVersion(version, item.add.version) > 0)) {
      next = {
        ...next,
        text,
        add: { version, byName: sender.name.slice(0, 80) },
      };
    }
  } else if (payload.kind === "check" && typeof payload.checked === "boolean") {
    if (!item.check || compareVersion(version, item.check.version) > 0) {
      next = {
        ...next,
        check: {
          version,
          checked: payload.checked,
          byName: sender.name.slice(0, 80),
        },
      };
    }
  } else if (payload.kind === "remove") {
    if (!item.removed || compareVersion(version, item.removed.version) > 0) {
      next = {
        ...next,
        removed: { version, byName: sender.name.slice(0, 80) },
      };
    }
  } else {
    return state;
  }

  if (next === item) return state;
  return { ...state, items: { ...state.items, [id]: next } };
}

// Removed stays removed whatever the arrival order: a remove that arrives
// before its add is a tombstone, not a lost update.
export function visibleItems(state) {
  return Object.values(state.items)
    .filter((item) => item.add && !item.removed)
    .map((item) => ({
      id: item.id,
      text: item.text,
      checked: Boolean(item.check?.checked),
      addedAt: item.add.version.at,
      addedBy: item.add.byName,
      addedByAddr: item.add.version.by,
      checkedBy: item.check?.checked ? item.check.byName : "",
      checkedByAddr: item.check?.checked ? item.check.version.by : "",
      removedBy: item.removed?.byName ?? "",
    }))
    .sort((left, right) =>
      left.addedAt === right.addedAt
        ? left.id < right.id
          ? -1
          : 1
        : left.addedAt - right.addedAt,
    );
}

export function newOpId(identity, now) {
  const random =
    globalThis.crypto?.randomUUID?.() ??
    Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
  return `${identity.addr.slice(0, 16)}-${now}-${random}`;
}

export function createAdd(text, identity, now = Date.now()) {
  const id = newOpId(identity, now);
  return {
    v: VERSION,
    kind: "add",
    id,
    text: String(text).trim().slice(0, 500),
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: id,
  };
}

export function createCheck(itemId, checked, identity, now = Date.now()) {
  return {
    v: VERSION,
    kind: "check",
    id: itemId,
    checked: Boolean(checked),
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}

export function createRemove(itemId, identity, now = Date.now()) {
  return {
    v: VERSION,
    kind: "remove",
    id: itemId,
    by: identity.addr,
    byName: identity.name,
    at: now,
    op: newOpId(identity, now),
  };
}
