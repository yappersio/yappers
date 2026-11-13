// Batch 12 performance evidence (F2, F3, F4, F5, F7), numeric only. Each run opens the 500-member
// Space (crowd-large-space) with its 300-message channel, measures one change, and prints counts.
// F1 has its own script (`member-change.mjs`).
//
//   node e2e/perf/batch12-perf.mjs --port 1446 --item f2
//
import { chromium } from "playwright-core";
import { previewIds } from "../preview/index.mjs";

const arg = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg("--port", "1446"));
const item = arg("--item", "f2");
const spaceId = previewIds.space("crowd-large-space");
const channelId = previewIds.channel("crowd-large-space", "general");
const localAccountId = previewIds.localAccountId;

/** Before React loads: counts the components each commit rendered. */
function installRenderCounter() {
  const counts = new Map();
  const named = (fiber) => {
    const type = fiber.type;
    if (type === null || type === undefined) return null;
    if (typeof type === "function") return type.displayName || type.name || null;
    if (typeof type === "object") {
      const inner = type.render ?? type.type;
      return type.displayName || inner?.displayName || inner?.name || null;
    }
    return null;
  };
  const visit = (fiber) => {
    for (let node = fiber; node !== null; node = node.sibling) {
      if ([0, 1, 11, 14, 15].includes(node.tag) && (node.alternate === null || (node.flags & 1) !== 0)) {
        const name = named(node);
        if (name !== null) counts.set(name, (counts.get(name) ?? 0) + 1);
      }
      if (node.child !== null && (node.alternate === null || node.child !== node.alternate.child)) visit(node.child);
    }
  };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject(renderer) {
      this.renderers.set(1, renderer);
      return 1;
    },
    checkDCE() {},
    onScheduleFiberRoot() {},
    onCommitFiberRoot(_id, root) {
      if (window.__UI_CPU_COUNTING__) visit(root.current.child);
    },
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
  };
  window.__UI_CPU_COUNTS__ = {
    reset() {
      counts.clear();
    },
    read() {
      return [...counts].sort((a, b) => b[1] - a[1]);
    },
  };
}

const browser = await chromium.launch({ channel: "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
const page = await context.newPage();
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
page.on("console", (message) => {
  if (message.type() === "error") errors.push(message.text());
});
await page.addInitScript(installRenderCounter);
await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));

const route = item === "f5" || item === "f7"
  ? `/spaces/${spaceId}`
  : `/spaces/${spaceId}/channels/${channelId}`;
const query = new URLSearchParams({
  scenario: "shell-switcher-many", look: "terminal-dark", locale: "en", quality: "full", route, run: "none",
});
await page.goto(`http://127.0.0.1:${port}/?${query}`);
await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
await page.evaluate(() => window.__HUB_PREVIEW__.ready);

/** Imports one source module in the page (the app already loaded most of them). */
async function loadModule(path) {
  return page.evaluate(async (path) => {
    const entry = performance.getEntriesByType("resource").find((candidate) => candidate.name.includes(path));
    return import(entry?.name ?? `/src/${path}`);
  }, path);
}

/** Wraps the Tauri invoke so a measurement can count command calls. */
async function countInvokes(fn) {
  return page.evaluate(async (source) => {
    const original = window.__TAURI_INTERNALS__.invoke;
    const calls = [];
    window.__TAURI_INTERNALS__.invoke = (command, ...rest) => {
      calls.push(command);
      return original.call(window.__TAURI_INTERNALS__, command, ...rest);
    };
    try {
      await (0, eval)(`(${source})`)();
    } finally {
      window.__TAURI_INTERNALS__.invoke = original;
    }
    return calls;
  }, fn.toString());
}

/** Loads the channel's 300 newest messages in the store. */
async function load300() {
  await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType("resource");
    const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
    const [state, messages] = await Promise.all([load("scopedSpaceQueryStore"), load("scopedChannelMessagesQuery")]);
    const store = state.scopedSpaceQueryStore;
    const key = `messages:${spaceId}:${channelId}`;
    for (let round = 0; round < 20 && store.getState().entries[key].messages.length < 300; round++) {
      await messages.loadOlderScopedChannelMessages(store, spaceId, channelId);
    }
    if (store.getState().entries[key].messages.length < 300) throw new Error("300-message setup failed");
  }, { spaceId, channelId });
}

let result;
if (item === "f2") {
  await load300();
  await page.evaluate(() => window.__HUB_PREVIEW__.navigate("/home"));
  await page.waitForTimeout(1_200);
  // Mute the Space so the notification watcher stays out of this measurement (its mute check
  // runs before any read in both versions).
  await page.evaluate(async ({ spaceId }) => {
    const entry = performance.getEntriesByType("resource")
      .find((candidate) => candidate.name.includes("/notifications/notificationLevels.ts"));
    const levels = await import(entry?.name ?? "/src/app/notifications/notificationLevels.ts");
    levels.setSpaceNotificationLevel(spaceId, "nothing");
  }, { spaceId });
  await page.waitForTimeout(1_500);
  result = await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType("resource");
    const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
    const [state, invalidation] = await Promise.all([load("scopedSpaceQueryStore"), load("scopedSpaceInvalidation")]);
    const store = state.scopedSpaceQueryStore;
    const key = `messages:${spaceId}:${channelId}`;
    const before = store.getState().entries[key];
    const leased = typeof store.getState().isLeased === "function" ? store.getState().isLeased(key) : null;
    const original = window.__TAURI_INTERNALS__.invoke;
    const calls = [];
    window.__TAURI_INTERNALS__.invoke = (command, ...rest) => {
      calls.push(command === "scoped_channel_messages"
        ? `msg:${new Error().stack.split("\n").slice(1, 5).join("|")}` : command);
      return original.call(window.__TAURI_INTERNALS__, command, ...rest);
    };
    invalidation.applyScopedInvalidation(store, [{ kind: "spaceChannel", spaceId, channelId }]);
    await new Promise((resolve) => setTimeout(resolve, 900));
    window.__TAURI_INTERNALS__.invoke = original;
    const after = store.getState().entries[key];
    return {
      rowsLoaded: before?.messages?.length ?? 0,
      leased,
      reads: calls.filter((command) => command.startsWith("msg:")).length,
      stacks: [...new Set(calls.filter((command) => command.startsWith("msg:")))],
      stale: after?.stale === true,
    };
  }, { spaceId, channelId });
} else if (item === "f3") {
  // The channel has no cached page, so the scoped invalidation owner has nothing to read; the
  // notification watcher is the only reader. Five events arrive 100 ms apart.
  await page.evaluate(() => window.__HUB_PREVIEW__.navigate("/home"));
  await page.waitForTimeout(1_500);
  result = await page.evaluate(async ({ spaceId, channelId, localAccountId }) => {
    const resources = performance.getEntriesByType("resource");
    const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
    const state = await load("scopedSpaceQueryStore");
    state.scopedSpaceQueryStore.getState().remove(`messages:${spaceId}:${channelId}`);
    await new Promise((resolve) => setTimeout(resolve, 500));
    const original = window.__TAURI_INTERNALS__.invoke;
    const calls = [];
    window.__TAURI_INTERNALS__.invoke = (command, ...rest) => {
      calls.push(command === "scoped_channel_messages"
        ? `msg:${new Error().stack.split("\n").slice(1, 5).join("|")}` : command);
      return original.call(window.__TAURI_INTERNALS__, command, ...rest);
    };
    for (let index = 0; index < 5; index += 1) {
      window.__HUB_TEST__.emitInvalidated({
        revision: 900_000 + index, accountId: localAccountId, sessionId: 1,
        full: false, fullCause: null, scopes: [{ kind: "spaceChannel", spaceId, channelId }],
      });
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    window.__TAURI_INTERNALS__.invoke = original;
    return {
      reads: calls.filter((command) => command.startsWith("msg:")).length,
      stacks: [...new Set(calls.filter((command) => command.startsWith("msg:")))],
    };
  }, { spaceId, channelId, localAccountId });
} else if (item === "f4") {
  await load300();
  await page.evaluate(({ spaceId }) => window.__HUB_PREVIEW__.backend.invoke("preview_pad_members", {
    spaceId, count: 1_000, named: false,
  }), { spaceId });
  result = await page.evaluate(async ({ spaceId }) => {
    const resources = performance.getEntriesByType("resource");
    const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
    const [state, queries] = await Promise.all([load("scopedSpaceQueryStore"), load("scopedSpaceQueries")]);
    const store = state.scopedSpaceQueryStore;
    await queries.fetchScopedSpaceMembers(store, spaceId);
    await queries.loadMoreScopedSpaceMembers(store, spaceId);
    await queries.loadMoreScopedSpaceMembers(store, spaceId);
    const key = `members:${spaceId}`;
    const before = store.getState().entries[key];
    const original = window.__TAURI_INTERNALS__.invoke;
    const calls = [];
    window.__TAURI_INTERNALS__.invoke = (command, ...rest) => {
      calls.push(command);
      return original.call(window.__TAURI_INTERNALS__, command, ...rest);
    };
    const invalidation = await load("scopedSpaceInvalidation");
    invalidation.applyScopedInvalidation(store, [{ kind: "space", spaceId }]);
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    window.__TAURI_INTERNALS__.invoke = original;
    return {
      rowsBefore: before?.members?.length ?? 0,
      pageReads: calls.filter((command) => command === "scoped_space_members_page").length,
      rowsAfter: store.getState().entries[key]?.members?.length ?? 0,
    };
  }, { spaceId });
} else if (item === "f5") {
  await page.waitForFunction(() => document.querySelectorAll('[data-scope="space-members"][data-part="row"]').length > 0, null, { timeout: 20_000 });
  await page.waitForTimeout(600);
  result = await page.evaluate(async ({ spaceId, localAccountId }) => {
    const rowsBefore = document.querySelectorAll('[data-scope="space-members"][data-part="row"]').length;
    window.__UI_CPU_COUNTS__.reset();
    window.__UI_CPU_COUNTING__ = true;
    window.__HUB_TEST__.emitInvalidated({
      revision: 910_000, accountId: localAccountId, sessionId: 1,
      full: false, fullCause: null, scopes: [{ kind: "spacePresence", spaceId }],
    });
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    window.__UI_CPU_COUNTING__ = false;
    const counts = Object.fromEntries(window.__UI_CPU_COUNTS__.read());
    return { rowsBefore, memberRows: counts.ScopedMemberRow ?? 0, avatars: counts.HubAvatar ?? 0 };
  }, { spaceId, localAccountId });
} else if (item === "f7") {
  await page.waitForFunction(() => document.querySelectorAll('[data-scope="space-members"][data-part="row"]').length > 0, null, { timeout: 20_000 });
  await page.waitForTimeout(600);
  result = await page.evaluate(async ({ spaceId }) => {
    const resources = performance.getEntriesByType("resource");
    const load = (filename) => import(resources.find((entry) => entry.name.includes(`/scopedSpaceSpaces/${filename}.ts`)).name);
    const loadPath = (path) => import(resources.find((entry) => entry.name.includes(path))?.name ?? `/src/${path}`);
    const [state, photos] = await Promise.all([
      loadPath("scopedSpaces/scopedSpaceQueryStore.ts"), loadPath("state/photos/personPhotos.ts"),
    ]);
    const store = state.scopedSpaceQueryStore;
    const members = store.getState().entries[`members:${spaceId}`]?.members ?? [];
    const accounts = members.map((member) => member.accountId).slice(0, 500);
    const mark = (revision) => ({ hasAvatar: true, photoHash: null, revision, spaceId });
    // The wake-up count: 500 listeners, one mark changed.
    let woke = 0;
    const stops = [];
    if (typeof photos.subscribePhotoMark === "function") {
      for (const accountId of accounts) stops.push(photos.subscribePhotoMark(accountId, () => { woke += 1; }));
    } else {
      for (let index = 0; index < accounts.length; index += 1) stops.push(photos.photoMarks.subscribe(() => { woke += 1; }));
    }
    photos.publishPhotoMarks([[accounts[0], mark(7)]]);
    for (const stop of stops) stop();
    // The marks kept after the Space's member entry is evicted.
    photos.publishPhotoMarks(accounts.map((accountId) => [accountId, mark(3)]));
    const marks = photos.photoMarks.getState().marks;
    const keptBefore = marks instanceof Map ? marks.size : Object.keys(marks).length;
    store.getState().remove(`members:${spaceId}`);
    const after = photos.photoMarks.getState().marks;
    const keptAfter = after instanceof Map ? after.size : Object.keys(after).length;
    return { listeners: accounts.length, woke, keptBefore, keptAfter,
      perAccountSubscribers: typeof photos.subscribePhotoMark === "function" };
  }, { spaceId });
} else {
  throw new Error(`unknown item ${item}`);
}

console.log(JSON.stringify({ item, ...result, errors }, null, 2));
await browser.close();
