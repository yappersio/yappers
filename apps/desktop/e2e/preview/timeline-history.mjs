import { HISTORY_CHANNEL, HISTORY_DM_QUOTE, HISTORY_PEER, HISTORY_SIZE, HISTORY_SPACE } from "./timeline-history-backend.mjs";

const viewport = '[data-scope="timeline"][data-part="viewport"]:visible';
const row = '[data-scope="message-row"][data-part="row"]';
const wheelStep = 240;
const tolerance = 2;
const seedNewest = `TEST history ${HISTORY_SIZE}`;

function dmChangeStamp(page) {
  return page.evaluate(async (peer) => {
    const { conversationKey, conversationStore } = await import("/src/features/messages/conversationStore.ts");
    const state = conversationStore.getState();
    return state.accountId === null ? 0 : state.entries[conversationKey(state.accountId, peer)]?.window.changedAt ?? 0;
  }, HISTORY_PEER);
}

async function sample(page, watched = null) {
  return page.locator(viewport).first().evaluate((element, { row, watched }) => {
    const box = element.getBoundingClientRect();
    const rows = [...element.querySelectorAll(row)];
    const visible = rows.filter((candidate) => {
      const bounds = candidate.getBoundingClientRect();
      return bounds.bottom > box.top && bounds.top < box.bottom;
    });
    const first = visible[0];
    const last = visible.at(-1);
    const matching = watched === null ? first : rows.find((candidate) => candidate.dataset.key === watched);
    const offset = matching ? matching.getBoundingClientRect().top - box.top : null;
    const number = (value) => Math.round(value * 100) / 100;
    return {
      top: number(element.scrollTop),
      bottom: number(element.scrollHeight - element.clientHeight - element.scrollTop),
      first: first?.dataset.key ?? null,
      offset: offset === null ? null : number(offset),
      anchorTop: offset === null ? null : number(element.scrollTop + offset),
      last: last?.dataset.key ?? null,
      newestText: last?.textContent ?? "",
      count: Number(element.parentElement.dataset.messageCount),
      windowed: element.parentElement.hasAttribute("data-windowed"),
    };
  }, { row, watched });
}

async function frames(page, count = 4) {
  await page.evaluate((count) => new Promise((resolve) => {
    const next = () => { if (--count <= 0) resolve(); else requestAnimationFrame(next); };
    requestAnimationFrame(next);
  }), count);
}

async function wheelUntil(page, direction, condition, maxSteps = 70) {
  const box = await page.locator(viewport).first().boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let step = 0; step < maxSteps; step += 1) {
    if (await condition()) return true;
    await page.mouse.wheel(0, wheelStep * direction);
    await frames(page, 2);
  }
  return condition();
}

async function traceWheel(page, watched = null) {
  const read = await page.locator(viewport).first().evaluateHandle((element, watched) => {
    const events = [];
    let written = 0;
    let unreported = 0;
    let lastObserved = element.scrollTop;
    const push = (event) => {
      const target = watched === null ? null : element.querySelector(`[data-key="${CSS.escape(watched)}"][data-part="row"]`);
      const rowTop = target?.getBoundingClientRect().top;
      events.push({ ...event, top: element.scrollTop, height: element.scrollHeight,
        ...(rowTop === undefined ? {} : { rowOffset: rowTop - element.getBoundingClientRect().top }) });
      if (events.length > 16) events.shift();
    };
    const input = (event) => push({
      kind: "wheel",
      delta: event.deltaY,
      target: event.target instanceof Element ? event.target.closest("[data-scope]")?.getAttribute("data-scope") : null,
      inTimeline: element.contains(event.target),
      prevented: event.defaultPrevented,
    });
    const scroll = () => {
      lastObserved = element.scrollTop;
      push({ kind: "scroll" });
    };
    const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
    Object.defineProperty(element, "scrollTop", {
      configurable: true,
      get() { return descriptor.get.call(this); },
      set(top) {
        const before = descriptor.get.call(this);
        // The browser can clamp to zero during the in-flow to windowed commit.
        // A 32 px wheel step cannot produce this change.
        if (before === 0 && lastObserved > 96) unreported -= lastObserved;
        push({ kind: "timeline correction", requested: top });
        descriptor.set.call(this, top);
        lastObserved = descriptor.get.call(this);
        written += lastObserved - before;
      },
    });
    window.addEventListener("wheel", input, { passive: true });
    element.addEventListener("scroll", scroll);
    return () => {
      window.removeEventListener("wheel", input);
      element.removeEventListener("scroll", scroll);
      delete element.scrollTop;
      return { events, written, unreported };
    };
  }, watched);
  return async () => {
    try {
      return await read.evaluate((finish) => finish());
    } finally {
      await read.dispose();
    }
  };
}

function atNewest(state, text) {
  return Math.abs(state.bottom) <= tolerance && state.newestText.includes(text);
}

async function checkLogicalEdges(page, archived) {
  return page.locator(viewport).first().evaluate((element, archived) => {
    const items = [...element.querySelectorAll('[data-scope="timeline"][data-part="item"]')];
    const markersMatch = items.every((item) => item.hasAttribute("data-first") === (item.dataset.index === "0") &&
      item.hasAttribute("data-newest") === (!archived &&
        Number(item.dataset.index) + 1 === Number(item.getAttribute("aria-setsize"))));
    const classes = document.documentElement.classList;
    if (classes.contains("hub-exp-terminal")) {
      const groups = items.filter((item) => item.dataset.index !== "0")
        .map((item) => item.querySelector(".hub-scope-message-group.hub-part-group")).filter(Boolean);
      return markersMatch && new Set(groups.map((group) => getComputedStyle(group).paddingBlockStart)).size <= 1;
    }
    if (classes.contains("hub-exp-relay")) {
      const labels = [...element.querySelectorAll(".hub-scope-space-message.hub-part-tick-label")];
      return markersMatch && labels.every((label) => getComputedStyle(label).display === "none" ||
        label.closest('[data-scope="timeline"][data-part="item"]').hasAttribute("data-newest"));
    }
    return markersMatch;
  }, archived);
}

async function settle(page, condition) {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    await frames(page);
    if (await condition()) return true;
  }
  return false;
}

async function growBetweenRows(page, first, original, whenPageCommits = false) {
  return page.locator(viewport).first().evaluate((element, { row, first, original, whenPageCommits }) => {
    const grow = () => {
      const rows = [...element.querySelectorAll(row)];
      const start = rows.findIndex((candidate) => candidate.dataset.key === first);
      const end = rows.findIndex((candidate) => candidate.dataset.key === original);
      if (start < 0 || end - start < 2) return null;
      const between = rows[start + 1];
      between.style.paddingBlockEnd = `${parseFloat(getComputedStyle(between).paddingBlockEnd) + 120}px`;
      return between.dataset.key;
    };
    if (!whenPageCommits) return grow();
    const root = element.parentElement;
    const count = Number(root.dataset.messageCount);
    window.__TL_RESIZE_DURING_PREPEND__ = new Promise((resolve) => {
      const observer = new MutationObserver(() => {
        if (Number(root.dataset.messageCount) <= count) return;
        const grown = grow();
        if (grown === null) return;
        observer.disconnect();
        clearTimeout(deadline);
        resolve(grown);
      });
      const deadline = setTimeout(() => { observer.disconnect(); resolve(null); }, 3000);
      observer.observe(root, { attributeFilter: ["data-message-count"], childList: true, subtree: true });
    });
  }, { row, first, original, whenPageCommits });
}

async function positionForLateResize(page) {
  const distance = await page.locator(viewport).first().evaluate((element, row) => {
    const start = element.scrollTop;
    const top = element.getBoundingClientRect().top;
    const ends = [...element.querySelectorAll(row)].map((candidate) => start + candidate.getBoundingClientRect().bottom - top);
    // Leave a row between the current anchor and the one six 40 px steps will reach.
    for (let distance = 0; distance < element.clientHeight; distance += 16) {
      const before = ends.findIndex((end) => end > start + distance);
      const after = ends.findIndex((end) => end > start + distance - 240);
      if (after >= 0 && before - after >= 2) return distance;
    }
    throw new Error("No suitable rows for the held-page resize fixture");
  }, row);
  if (distance > 0) {
    await page.mouse.wheel(0, distance);
    await frames(page, 8);
  }
}

async function growLastGroup(page) {
  return page.locator(viewport).first().evaluate((element) => new Promise((resolve, reject) => {
    const item = element.querySelector('[data-scope="timeline"][data-part="item"][data-newest]');
    if (!item) { reject(new Error("Newest group is not mounted")); return; }
    const height = item.getBoundingClientRect().height;
    const observer = new ResizeObserver(() => {
      const growth = item.getBoundingClientRect().height - height;
      if (growth < 119) return;
      observer.disconnect();
      clearTimeout(deadline);
      resolve({ growth, gap: element.scrollHeight - element.clientHeight - element.scrollTop });
    });
    const deadline = setTimeout(() => {
      observer.disconnect();
      reject(new Error("Windowed last group did not grow"));
    }, 3000);
    observer.observe(item, { box: "border-box" });
    requestAnimationFrame(() => {
      item.style.paddingBlockEnd = `${parseFloat(getComputedStyle(item).paddingBlockEnd) + 120}px`;
    });
  }));
}

export async function auditTimelineHistory(page, timeline, caseName) {
  page.on("console", async (message) => {
    if (!message.text().includes("React Router caught")) return;
    const stacks = await Promise.all(message.args().map((argument) =>
      argument.evaluate((value) => value?.stack ?? value?.componentStack ?? null).catch(() => null)));
    for (const stack of stacks.filter(Boolean)) process.stdout.write(`${caseName} ${stack}\n`);
  });
  const problems = [];
  const probe = (action) => page.evaluate(action);
  const status = () => probe(() => window.__HUB_TIMELINE_TEST__.status());
  const jump = page.locator('[data-scope="timeline"][data-part="jump"][data-state="open"]').first();
  const newest = () => sample(page);
  const record = (name, pass, before, after, facts = {}) => {
    const describe = ({ newestText, ...measurements }) => measurements;
    process.stdout.write(`timeline ${JSON.stringify({
      case: caseName, name, pass, before: describe(before), after: describe(after), ...facts,
    })}\n`);
    if (!pass) problems.push(`Timeline: ${name}`);
  };
  const waitNewest = (text) => settle(page, async () => atNewest(await newest(), text));
  const scrollUp = (pages) => wheelUntil(page, -1, async () => (await status()).completed >= pages);
  const jumpToNewest = async (name, text, keyboard = false) => {
    const before = await newest();
    const activated = (await jump.count()) > 0;
    if (activated) {
      if (keyboard) { await jump.focus(); await page.keyboard.press("Enter"); }
      else await jump.click();
    }
    await waitNewest(text);
    const after = await newest();
    record(name, activated && atNewest(after, text), before, after, { activated });
  };

  try {
    await page.locator(viewport).first().waitFor({ state: "visible", timeout: 12_000 });
  } catch {
    const screen = await page.evaluate(() => ({
      route: location.pathname + location.hash,
      fixtureInstalled: window.__HUB_TIMELINE_TEST__ !== undefined,
      text: document.body.innerText.slice(-800),
    }));
    throw new Error(`Timeline did not render: ${JSON.stringify(screen)}`);
  }
  await waitNewest(seedNewest);
  const initial = await newest();
  record("initial newest", atNewest(initial, seedNewest), initial, initial);

  const resize = await page.locator(viewport).first().evaluate((element) => new Promise((resolve, reject) => {
    const height = element.clientHeight;
    const observer = new ResizeObserver(() => {
      if (element.clientHeight === height) return;
      observer.disconnect();
      clearTimeout(deadline);
      resolve({ gap: element.scrollHeight - element.clientHeight - element.scrollTop, height: element.clientHeight });
    });
    const deadline = setTimeout(() => {
      observer.disconnect();
      reject(new Error("Timeline viewport did not resize"));
    }, 3000);
    observer.observe(element);
    element.style.blockSize = `${height - 48}px`;
  }));
  const resized = await newest();
  record("resize keeps newest visible before paint", Math.abs(resize.gap) <= tolerance &&
    atNewest(resized, seedNewest), initial, resized, resize);
  await page.locator(viewport).first().evaluate((element) => element.style.removeProperty("block-size"));
  await waitNewest(seedNewest);

  // Measure every page through the windowing threshold and one page beyond it.
  // Wheel events bracket the release and keep moving the viewport as the reply commits.
  for (let windowedBefore = false; !windowedBefore;) {
    await probe(() => window.__HUB_TIMELINE_TEST__.holdOlder());
    const requested = await wheelUntil(page, -1, async () => (await status()).pending);
    await frames(page);
    const before = await newest();
    windowedBefore = before.windowed;
    const pending = await status();
    if (!requested) throw new Error("Timeline did not request its next older page");
    const wheelDelta = -96;
    const finishPrependTrace = await traceWheel(page, before.first);
    await page.mouse.wheel(0, -32);
    await frames(page, 2);
    await probe(() => window.__HUB_TIMELINE_TEST__.releaseOlder());
    await page.mouse.wheel(0, -32);
    await frames(page, 2);
    await page.mouse.wheel(0, -32);
    const loaded = await settle(page, async () => (await status()).completed > pending.completed &&
      (await newest()).count > before.count);
    await frames(page, 10);
    const after = await sample(page, before.first);
    const { events, written, unreported } = await finishPrependTrace();
    const counts = await status();
    const prepended = after.anchorTop === null || before.anchorTop === null ? null : after.anchorTop - before.anchorTop;
    // WebKit can coalesce wheel events around a layout correction. Account for
    // the native movement separately from every scrollTop write by the UI.
    const nativeDelta = after.top - before.top - written - unreported;
    const applied = loaded && counts.completed === pending.completed + 1 && counts.reads === pending.reads;
    // Before windowing, verify the commit itself. A late thumbnail resize
    // below the newly visible row has its own anchor after settlement.
    const correction = events.find((event) => event.kind === "timeline correction" && event.requested > event.top + 100);
    const committedOffset = correction === undefined ? null : correction.rowOffset - (correction.requested - correction.top);
    const wheelAtCommit = correction === undefined ? null : correction.top - before.top;
    const preservedAtCommit = wheelAtCommit !== null && before.offset !== null &&
      Math.abs(committedOffset - before.offset + wheelAtCommit) <= tolerance;
    const preservedWindowed =
      before.first !== null && before.offset !== null && after.offset !== null && prepended > 0 &&
      nativeDelta <= -32 + tolerance && nativeDelta >= wheelDelta - tolerance &&
      Math.abs(after.offset - before.offset + nativeDelta) <= tolerance;
    const preserved = applied && (before.windowed || after.windowed ? preservedWindowed : preservedAtCommit);
    record(before.windowed ? "wheel during windowed prepend" : after.windowed ? "wheel during windowing transition" : "wheel during prepend",
      preserved, before, after,
      { prepended, wheelDelta, nativeDelta, completed: counts.completed, ...(preserved ? {} : { events }) });
    if (!loaded) throw new Error("Timeline did not finish applying the older page");
  }

  if (timeline === "space" && caseName.includes("base-")) {
    await probe(() => window.__HUB_TIMELINE_TEST__.holdOlder());
    if (!await wheelUntil(page, -1, async () => (await status()).pending)) {
      throw new Error("No held older page for the late resize");
    }
    await positionForLateResize(page);
    const before = await newest();
    for (let step = 0; step < 6; step += 1) {
      await page.mouse.wheel(0, -40);
      await frames(page, 2);
    }
    const beforePendingResize = await newest();
    const grewWhilePending = await growBetweenRows(page, beforePendingResize.first, before.first);
    await frames(page, 12);
    const pendingResize = await sample(page, beforePendingResize.first);
    record("resize below the reader while paging is pending", grewWhilePending !== null &&
      pendingResize.first === beforePendingResize.first && Math.abs(pendingResize.top - beforePendingResize.top) <= tolerance &&
      Math.abs(pendingResize.offset - beforePendingResize.offset) <= tolerance, beforePendingResize, pendingResize);
    if (grewWhilePending !== null) {
      await page.locator(`${row}[data-key="${grewWhilePending}"]`).evaluate((element) =>
        element.style.removeProperty("padding-block-end"));
      await frames(page, 6);
    }
    const beforeMeasuringResize = await newest();
    await growBetweenRows(page, beforeMeasuringResize.first, before.first, true);
    await probe(() => window.__HUB_TIMELINE_TEST__.releaseOlder());
    if (!await settle(page, async () => (await newest()).count > before.count)) {
      throw new Error("The late-resize prepend did not finish");
    }
    await frames(page, 12);
    const grewWhileMeasuring = await probe(() => window.__TL_RESIZE_DURING_PREPEND__);
    const measuringResize = await sample(page, beforeMeasuringResize.first);
    record("resize below the reader during prepend measurement", grewWhileMeasuring !== null &&
      measuringResize.first === beforeMeasuringResize.first &&
      Math.abs(measuringResize.offset - beforeMeasuringResize.offset) <= tolerance, beforeMeasuringResize, measuringResize);
    if (grewWhileMeasuring !== null) {
      await page.locator(`${row}[data-key="${grewWhileMeasuring}"]`).evaluate((element) =>
        element.style.removeProperty("padding-block-end"));
      await frames(page, 6);
    }
    const reading = await newest();
    const changed = await page.locator(viewport).first().evaluate((element, { row, first, original }) => {
      const rows = [...element.querySelectorAll(row)];
      const start = rows.findIndex((candidate) => candidate.dataset.key === first);
      const end = rows.findIndex((candidate) => candidate.dataset.key === original);
      if (start < 0 || end - start < 2) return null;
      const between = rows[start + 1];
      between.style.paddingBlockEnd = `${parseFloat(getComputedStyle(between).paddingBlockEnd) + 120}px`;
      return between.dataset.key;
    }, { row, first: reading.first, original: before.first });
    await frames(page, 12);
    const grown = await sample(page, reading.first);
    record("late resize below the settled reader row keeps its position", changed !== null &&
      grown.first === reading.first && Math.abs(grown.offset - reading.offset) <= tolerance &&
      Math.abs(grown.top - reading.top) <= tolerance, reading, grown, { grew: changed, original: before.first });
    if (changed !== null) await page.locator(`${row}[data-key="${changed}"]`).evaluate((element) =>
      element.style.removeProperty("padding-block-end"));
    await frames(page, 8);
  }

  const windowed = await newest();
  record("windowed rows keep logical edge styling", await checkLogicalEdges(page, false), windowed, windowed);
  await frames(page, 10);
  const downFrom = await newest();
  const finishTrace = await traceWheel(page);
  const down = await wheelUntil(page, 1, async () => atNewest(await newest(), seedNewest), 350);
  const trace = await finishTrace();
  record("wheel reaches newest", down && downFrom.bottom > tolerance, downFrom, await newest(),
    { olderReads: (await status()).reads, ...(down ? {} : { trace }) });

  const beforeGrowth = await newest();
  const grew = await growLastGroup(page);
  await frames(page, 12);
  const afterGrowth = await newest();
  record("windowed last group growth stays pinned before paint", beforeGrowth.windowed && beforeGrowth.count > 100 &&
    Math.abs(grew.gap) <= tolerance && atNewest(afterGrowth, seedNewest), beforeGrowth, afterGrowth, grew);
  await page.locator(viewport).first().locator('[data-scope="timeline"][data-part="item"][data-newest]')
    .evaluate((element) => element.style.removeProperty("padding-block-end"));
  await waitNewest(seedNewest);

  const completed = (await status()).completed;
  if (!await scrollUp(completed + 1)) throw new Error("Timeline did not apply another older page");
  await frames(page, 10);
  await probe(() => window.__HUB_TIMELINE_TEST__.holdOlder());
  if (!await wheelUntil(page, -1, async () => (await status()).pending)) throw new Error("No pending older page at the jump");
  const pendingJump = await status();
  await jumpToNewest("jump while an older page is pending", seedNewest);
  const beforeLateOlder = await newest();
  await probe(() => window.__HUB_TIMELINE_TEST__.releaseOlder());
  const lateOlder = await settle(page, async () => (await status()).completed === pendingJump.completed + 1);
  await frames(page, 10);
  const afterLateOlder = await newest();
  record("late older page leaves newest attached", lateOlder &&
    afterLateOlder.count === beforeLateOlder.count && atNewest(afterLateOlder, seedNewest), beforeLateOlder, afterLateOlder);
  const newestAfterJump = await newest();

  // The data window has evicted its newest page once its separate newer band appears.
  const newerBand = page.locator('[data-scope="timeline"][data-part="older"][data-edge="newer"]');
  const retentionLimit = timeline === "dm" ? 160 : 600;
  if (!await wheelUntil(page, -1, async () => (await newest()).count >= retentionLimit, 550)) {
    throw new Error("Timeline did not reach its retained history limit");
  }
  await probe(() => window.__HUB_TIMELINE_TEST__.holdOlder());
  if (!await wheelUntil(page, -1, async () => (await status()).pending)) throw new Error("No held eviction page");
  const beforeReversal = await newest();
  if (timeline === "space") {
    await probe(() => window.__HUB_TIMELINE_TEST__.holdTail());
    await page.evaluate(async ({ space, channel }) => {
      const { loadScopedChannelMessages } = await import("/src/features/scopedSpaces/scopedChannelMessagesQuery.ts");
      const { scopedSpaceQueryStore } = await import("/src/features/scopedSpaces/scopedSpaceQueryStore.ts");
      void loadScopedChannelMessages(scopedSpaceQueryStore, space, channel);
    }, { space: HISTORY_SPACE, channel: HISTORY_CHANNEL });
    if (!await settle(page, async () => (await status()).tailPending)) throw new Error("The Space refresh was not held");
    await probe(() => window.__HUB_TIMELINE_TEST__.failTail());
    const refreshFailed = await settle(page, () => page.evaluate(async ({ space, channel }) => {
      const { scopedSpaceQueryStore } = await import("/src/features/scopedSpaces/scopedSpaceQueryStore.ts");
      const { scopedChannelMessagesKey } = await import("/src/features/scopedSpaces/scopedSpaceQueryRuntime.ts");
      return scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(space, channel)]?.status === "error";
    }, { space: HISTORY_SPACE, channel: HISTORY_CHANNEL }));
    if (!refreshFailed) throw new Error("The Space background refresh did not record its failure");
  }
  const manualBottom = await wheelUntil(page, 1, async () => atNewest(await newest(), seedNewest), 550);
  const beforeEvictionRelease = await newest();
  const readsAtBottom = (await status()).newerCompleted;
  const beforeEvictionReply = (await status()).completed;
  await probe(() => window.__HUB_TIMELINE_TEST__.releaseOlder());
  const replied = await settle(page, async () => (await status()).completed === beforeEvictionReply + 1);
  await frames(page, 12);
  const afterReversal = await newest();
  record("manual return cancels the pending eviction page", manualBottom && replied &&
    afterReversal.count === beforeEvictionRelease.count && atNewest(afterReversal, seedNewest) && (await newerBand.count()) === 0 &&
    (await status()).newerCompleted === readsAtBottom, beforeReversal, afterReversal);
  // Reset the original run if the regression displaced it.
  if (!atNewest(afterReversal, seedNewest)) await jumpToNewest("recover after reversal", seedNewest);
  const finishEvictionTrace = await traceWheel(page);
  const eviction = await wheelUntil(page, -1, async () => (await newerBand.count()) > 0, 550);
  const evictionTrace = await finishEvictionTrace();
  await frames(page, 10);
  const detached = await newest();
  record("newest page evicted", eviction, newestAfterJump, detached,
    { olderReads: (await status()).reads, ...(eviction ? {} : { trace: evictionTrace }) });
  if (!eviction) throw new Error("Timeline did not detach from newest");
  record("detached rows keep logical edge styling", await checkLogicalEdges(page, true), detached, detached);

  {
    await probe(() => window.__HUB_TIMELINE_TEST__.holdTail());
    await jump.click();
    if (!await settle(page, async () => (await status()).tailPending)) throw new Error("The jump was not held");
    const readsBeforeDecline = (await status()).reads;
    await wheelUntil(page, -1, async () => (await newest()).top === 0);
    const declined = (await status()).reads === readsBeforeDecline;
    await probe(() => window.__HUB_TIMELINE_TEST__.failTail());
    await frames(page, 10);
    const beforeRetry = await newest();
    await page.mouse.wheel(0, -32);
    await settle(page, async () => (await status()).reads > readsBeforeDecline);
    await frames(page, 12);
    const reads = (await status()).reads - readsBeforeDecline;
    record("paging resumes on the first gesture after a declined read", declined && reads === 1,
      beforeRetry, await newest(), { reads });
  }

  await probe(() => window.__HUB_TIMELINE_TEST__.holdNewer());
  const beforeManual = await newest();
  const newerBefore = (await status()).newerCompleted;
  const newerRequested = await wheelUntil(page, 1, async () => (await status()).newerPending, 400);
  if (!newerRequested) throw new Error("Downward wheel did not request newer history");
  // Let the delayed read outlast the old reader-intent timer.
  await page.waitForTimeout(1_700);
  if (timeline === "dm") await probe(() => window.__HUB_TIMELINE_TEST__.holdCapturedTail("around"));
  await probe(() => window.__HUB_TIMELINE_TEST__.releaseNewer());
  const newerLoaded = await settle(page, async () => {
    const current = await status();
    return current.newerCompleted > newerBefore || current.capturedTailPending;
  });
  let manualNewest = seedNewest;
  let invalidatedDuringReturn = true;
  if (timeline === "dm") {
    if (!await wheelUntil(page, 1, async () => (await status()).capturedTailPending, 400)) {
      throw new Error("The final DM newer page did not capture the live tail");
    }
    const capturedAt = await dmChangeStamp(page);
    manualNewest = "TEST incoming after the manual return captured its page";
    await page.evaluate((text) => window.__HUB_TIMELINE_TEST__.receive("dm", text), manualNewest);
    invalidatedDuringReturn = await settle(page, async () => await dmChangeStamp(page) > capturedAt);
    await probe(() => window.__HUB_TIMELINE_TEST__.releaseCapturedTail());
  }
  const returned = await wheelUntil(page, 1, async () =>
    (await newerBand.count()) === 0 && atNewest(await newest(), manualNewest), 400);
  record(timeline === "dm" ? "manual return catches up after the final around snapshot" : "manual return after eviction",
    newerLoaded && invalidatedDuringReturn && returned, beforeManual, await newest(),
    { newerPages: (await status()).newerCompleted - newerBefore });

  if (!await wheelUntil(page, -1, async () => (await newerBand.count()) > 0, 550)) {
    throw new Error("Timeline did not detach a second time for the keyboard jump");
  }
  let keyboardNewest = seedNewest;
  {
    const archivedSend = "TEST confirmed send from evicted history";
    const archivedBefore = await newest();
    const composer = page.locator("textarea:visible").last();
    await probe(() => {
      window.__HUB_TIMELINE_TEST__.holdSend();
      window.__HUB_TIMELINE_TEST__.holdTail();
    });
    await composer.fill(archivedSend);
    await composer.press("Enter");
    if (!await settle(page, async () => {
      const pending = await status();
      return pending.tailPending && pending.sendPending;
    })) throw new Error("The send and its initial newest read were not held");
    const beforePress = await newest();
    const box = await page.locator(viewport).first().boundingBox();
    await page.mouse.click(box.x + 8, box.y + box.height / 2);
    const pressed = await newest();
    record("press while the send waits leaves the viewport in place", pressed.first === beforePress.first &&
      Math.abs(pressed.top - beforePress.top) <= tolerance, beforePress, pressed);
    await probe(() => window.__HUB_TIMELINE_TEST__.failTail());
    await frames(page, 10);
    await probe(() => window.__HUB_TIMELINE_TEST__.releaseSend());
    const archivedRow = page.locator(viewport).first().locator(`${row}:not([data-pending])`)
      .filter({ hasText: archivedSend });
    await waitNewest(archivedSend);
    const archivedAfter = await newest();
    const confirmed = (await archivedRow.count()) > 0 && atNewest(archivedAfter, archivedSend);
    record("confirmed send reaches newest after the initial read fails", confirmed &&
      (await newerBand.count()) === 0, archivedBefore, archivedAfter);
    if (!confirmed) await jumpToNewest("recover after the failed send-follow", archivedSend);
    if (!await wheelUntil(page, -1, async () => (await newerBand.count()) > 0, 550)) {
      throw new Error("Timeline did not detach after the archived send");
    }
    keyboardNewest = archivedSend;
  }
  if (timeline === "dm") {
    const beforeJump = await newest();
    await probe(() => window.__HUB_TIMELINE_TEST__.holdCapturedTail());
    await jump.focus();
    await page.keyboard.press("Enter");
    if (!await settle(page, async () => (await status()).capturedTailPending)) {
      throw new Error("The DM jump did not capture its newest page");
    }
    const capturedAt = await dmChangeStamp(page);
    const arrived = "TEST incoming after the jump captured its page";
    await page.evaluate((text) => window.__HUB_TIMELINE_TEST__.receive("dm", text), arrived);
    const invalidated = await settle(page, async () => await dmChangeStamp(page) > capturedAt);
    await probe(() => window.__HUB_TIMELINE_TEST__.releaseCapturedTail());
    const caughtUp = await waitNewest(arrived);
    record("keyboard jump catches up with an incoming DM after its captured response",
      invalidated && caughtUp, beforeJump, await newest());
  } else await jumpToNewest("keyboard jump after eviction", keyboardNewest, true);

  // Tab from the first visible row into the older mounted row, then back.
  const beforeTab = await newest();
  await page.locator(viewport).first().evaluate((element, { row, key }) => {
    [...element.querySelectorAll(row)].find((candidate) => candidate.dataset.key === key)?.focus({ preventScroll: true });
  }, { row, key: beforeTab.first });
  const focusedInView = () => page.locator(viewport).first().evaluate((element) => {
    const active = document.activeElement;
    if (!element.contains(active)) return false;
    const viewportBox = element.getBoundingClientRect();
    const bounds = active.getBoundingClientRect();
    return bounds.bottom > viewportBox.top && bounds.top < viewportBox.bottom;
  });
  await page.keyboard.press("Shift+Tab");
  await frames(page);
  const previousInView = await focusedInView();
  await page.keyboard.press("Tab");
  await frames(page);
  record("Tab and Shift+Tab keep focus in view", previousInView && await focusedInView(), beforeTab, await newest());

  await wheelUntil(page, -1, async () => (await newest()).bottom > 650);
  const beforeSend = await newest();
  const composer = page.locator("textarea:visible").last();
  const outgoing = "TEST outgoing after scrolling up";
  await composer.fill(outgoing);
  await composer.press("Enter");
  await waitNewest(outgoing);
  const sent = await newest();
  record("own send follows", beforeSend.bottom > tolerance && atNewest(sent, outgoing), beforeSend, sent);
  // The optimistic row can reach the bottom before its send reaches the backend.
  // Deliver the peer's next message after the outgoing row is confirmed.
  await page.locator(viewport).first().locator(`${row}:not([data-pending])`)
    .filter({ hasText: outgoing }).waitFor({ state: "visible" });
  await waitNewest(outgoing);
  const beforeIncoming = await newest();

  const receive = (text) => page.evaluate(({ timeline, text }) =>
    window.__HUB_TIMELINE_TEST__.receive(timeline, text), { timeline, text });
  await receive("TEST incoming at bottom");
  await waitNewest("TEST incoming at bottom");
  const incoming = await newest();
  record("incoming follows at bottom", atNewest(beforeIncoming, outgoing) &&
    atNewest(incoming, "TEST incoming at bottom"), beforeIncoming, incoming);

  await wheelUntil(page, -1, async () => (await newest()).bottom > 650);
  await frames(page);
  const reading = await newest();
  await receive("TEST incoming while reading");
  await settle(page, async () => (await newest()).count > reading.count);
  await frames(page, 10);
  const stayed = await sample(page, reading.first);
  record("incoming preserves reading position", stayed.count > reading.count && reading.first !== null &&
    stayed.first === reading.first && Math.abs(stayed.offset - reading.offset) <= tolerance,
  reading, stayed);
  await jumpToNewest("jump after incoming", "TEST incoming while reading");
  if (timeline === "dm") {
    const queryState = () => page.evaluate(async () => {
      const { conversationStore } = await import("/src/features/messages/conversationStore.ts");
      const entry = Object.values(conversationStore.getState().entries).find((entry) =>
        entry.messages.some((message) => message.text.startsWith("TEST history ")));
      return { strategy: entry?.newestStrategy, older: entry?.older.status, cursor: entry?.nextBeforeSeq };
    });
    await probe(() => window.__HUB_TIMELINE_TEST__.holdQuote());
    // Bring the edited fixture quote into the live page through the ordinary
    // coalesced refresh. Its activity notice can follow another read in flight.
    await page.evaluate(async (peer) => {
      const { conversationStore } = await import("/src/features/messages/conversationStore.ts");
      const { conversationQueryAdapter } = await import("/src/features/messages/ConversationQueryAdapter.ts");
      const account = conversationStore.getState().accountId;
      if (account !== null) await conversationQueryAdapter.refreshNewest(account, peer);
    }, HISTORY_PEER);
    const quote = page.locator(`${row}[data-archive-seq="${HISTORY_DM_QUOTE}"] button[data-scope="reply-quote"][aria-label*="TEST history 101"]`);
    await quote.focus();
    await page.keyboard.press("Enter");
    if (!await settle(page, async () => (await status()).quotePending)) throw new Error("Quote lookup did not start");
    const readsBeforeDecline = (await status()).reads;
    const atTop = await wheelUntil(page, -1, async () => (await newest()).top === 0);
    const declined = (await status()).reads === readsBeforeDecline;
    const held = await queryState();
    await probe(() => window.__HUB_TIMELINE_TEST__.failQuote());
    const quoteSettled = await settle(page, async () => (await queryState()).strategy === null);
    const settledQuery = await queryState();
    const beforeRetry = await newest();
    const retryTrace = await traceWheel(page);
    const box = await page.locator(viewport).first().boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, -32);
    await settle(page, async () => (await status()).reads > readsBeforeDecline);
    await frames(page, 12);
    const afterRetry = await newest();
    const reads = (await status()).reads - readsBeforeDecline;
    const trace = await retryTrace();
    record("next gesture after a declined page issues one read", atTop && declined && held.strategy === "around" &&
      quoteSettled && reads === 1, beforeRetry, afterRetry,
    { reads, ...(reads === 1 ? {} : { trace, atTop, declined, held, settledQuery, quoteSettled }) });
  }
  return problems;
}
