import { HISTORY_SIZE } from "./timeline-history-backend.mjs";

const viewport = '[data-scope="timeline"][data-part="viewport"]:visible';
const row = '[data-scope="message-row"][data-part="row"]';
const wheelStep = 240;
const tolerance = 2;
const seedNewest = `TEST history ${HISTORY_SIZE}`;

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

async function traceWheel(page) {
  const read = await page.locator(viewport).first().evaluateHandle((element) => {
    const events = [];
    const push = (event) => {
      events.push({ ...event, top: element.scrollTop });
      if (events.length > 16) events.shift();
    };
    const input = (event) => push({
      kind: "wheel",
      delta: event.deltaY,
      target: event.target instanceof Element ? event.target.closest("[data-scope]")?.getAttribute("data-scope") : null,
      inTimeline: element.contains(event.target),
      prevented: event.defaultPrevented,
    });
    const scroll = () => push({ kind: "scroll" });
    const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
    Object.defineProperty(element, "scrollTop", {
      configurable: true,
      get() { return descriptor.get.call(this); },
      set(top) {
        push({ kind: "timeline correction", requested: top });
        descriptor.set.call(this, top);
      },
    });
    window.addEventListener("wheel", input, { passive: true });
    element.addEventListener("scroll", scroll);
    return () => {
      window.removeEventListener("wheel", input);
      element.removeEventListener("scroll", scroll);
      delete element.scrollTop;
      return events;
    };
  });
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

async function settle(page, condition) {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    await frames(page);
    if (await condition()) return true;
  }
  return false;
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
  const scrollUp = (steps) => wheelUntil(page, -1, async () => (await status()).reads >= steps);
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

  await probe(() => window.__HUB_TIMELINE_TEST__.holdOlder());
  await wheelUntil(page, -1, async () => (await status()).pending);
  await frames(page);
  const before = await newest();
  const pending = await status();
  await probe(() => window.__HUB_TIMELINE_TEST__.releaseOlder());
  await settle(page, async () => (await newest()).count > before.count);
  await frames(page, 10);
  const after = await sample(page, before.first);
  const delta = after.top - before.top;
  const prepended = after.anchorTop === null || before.anchorTop === null ? null : after.anchorTop - before.anchorTop;
  record("prepend keeps anchor", pending.pending && after.count > before.count && before.first !== null &&
    after.first === before.first && prepended > 0 && Math.abs(delta - prepended) <= tolerance,
  before, after, { prepended, scrollDelta: delta });

  await scrollUp(3);
  await frames(page, 10);
  const downFrom = await newest();
  const finishTrace = await traceWheel(page);
  const down = await wheelUntil(page, 1, async () => atNewest(await newest(), seedNewest), 350);
  const trace = await finishTrace();
  record("wheel reaches newest", down && downFrom.bottom > tolerance, downFrom, await newest(),
    { olderReads: (await status()).reads, ...(down ? {} : { trace }) });

  const reads = (await status()).reads;
  await scrollUp(reads + 2);
  await frames(page, 10);
  await jumpToNewest("jump after several pages", seedNewest);
  const newestAfterJump = await newest();

  // The data window has evicted its newest page once its separate newer band appears.
  const newerBand = page.locator('[data-scope="timeline"][data-part="older"][data-edge="newer"]');
  const finishEvictionTrace = await traceWheel(page);
  const eviction = await wheelUntil(page, -1, async () => (await newerBand.count()) > 0, 550);
  const evictionTrace = await finishEvictionTrace();
  await frames(page, 10);
  const detached = await newest();
  record("newest page evicted", eviction, newestAfterJump, detached,
    { olderReads: (await status()).reads, ...(eviction ? {} : { trace: evictionTrace }) });
  await jumpToNewest("keyboard jump after eviction", seedNewest, true);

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
  return problems;
}
