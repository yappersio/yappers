import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { switchStatusStore } from "../../theme/experienceSwitch";
import { appQuiet, requestQuietIdle, whenAppQuiet } from "./appQuiet";
import { portalStore } from "./portalStore";
import type { PortalPhase } from "./types";

/** The idle callbacks the fake window holds until a test gives the browser idle time. */
let idle: Array<{ id: number; callback: IdleRequestCallback }> = [];
let nextId = 1;

function giveIdleTime(): void {
  const due = idle;
  idle = [];
  for (const entry of due) entry.callback({ didTimeout: false, timeRemaining: () => 50 });
}

const setPortal = (phase: PortalPhase) => portalStore.setState({ phase });
const setSwitch = (phase: "idle" | "preparing" | "animating") => switchStatusStore.setState({ phase });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
  idle = [];
  nextId = 1;
  Object.assign(globalThis, {
    window: {
      requestIdleCallback: (callback: IdleRequestCallback) => {
        idle.push({ id: nextId, callback });
        return nextId++;
      },
      cancelIdleCallback: (id: number) => {
        idle = idle.filter((entry) => entry.id !== id);
      },
    },
  });
  setPortal("idle");
  setSwitch("idle");
});

afterEach(() => {
  Reflect.deleteProperty(globalThis, "window");
  setPortal("idle");
  setSwitch("idle");
});

describe("appQuiet", () => {
  it("is quiet only while no portal and no switch runs", () => {
    expect(appQuiet()).toBe(true);
    setPortal("cover");
    expect(appQuiet()).toBe(false);
    setPortal("idle");
    setSwitch("preparing");
    expect(appQuiet()).toBe(false);
    setSwitch("animating");
    expect(appQuiet()).toBe(false);
    setSwitch("idle");
    expect(appQuiet()).toBe(true);
  });

  it("whenAppQuiet resolves at once in a quiet app, and after both have settled otherwise", async () => {
    await whenAppQuiet();
    setPortal("reveal");
    setSwitch("animating");
    let done = false;
    void whenAppQuiet().then(() => {
      done = true;
    });
    await settle();
    expect(done).toBe(false);
    setPortal("idle");
    await settle();
    expect(done).toBe(false);
    setSwitch("idle");
    await settle();
    expect(done).toBe(true);
  });
});

describe("requestQuietIdle", () => {
  it("runs the callback in an idle callback of a quiet app", async () => {
    const callback = vi.fn();
    requestQuietIdle(callback);
    await settle();
    expect(idle).toHaveLength(1);
    expect(callback).not.toHaveBeenCalled();
    giveIdleTime();
    expect(callback).toHaveBeenCalledTimes(1);
  });

  it("asks for no idle time while a portal or a switch runs, and only then when it ends", async () => {
    setPortal("hold");
    const callback = vi.fn();
    requestQuietIdle(callback);
    await settle();
    expect(idle).toHaveLength(0);
    setSwitch("animating");
    setPortal("idle");
    await settle();
    expect(idle).toHaveLength(0);
    setSwitch("idle");
    await settle();
    expect(idle).toHaveLength(1);
    giveIdleTime();
    expect(callback).toHaveBeenCalledTimes(1);
  });

  it("waits again when a portal starts between the request and the idle time", async () => {
    const callback = vi.fn();
    requestQuietIdle(callback);
    await settle();
    expect(idle).toHaveLength(1);
    setPortal("cover");
    giveIdleTime();
    expect(callback).not.toHaveBeenCalled();
    await settle();
    expect(idle).toHaveLength(0);
    setPortal("idle");
    await settle();
    giveIdleTime();
    expect(callback).toHaveBeenCalledTimes(1);
  });

  it("a cancelled request never runs, before the wait ends or after its idle request", async () => {
    setSwitch("preparing");
    const early = vi.fn();
    const cancelEarly = requestQuietIdle(early);
    cancelEarly();
    setSwitch("idle");
    await settle();
    expect(idle).toHaveLength(0);

    const late = vi.fn();
    const cancelLate = requestQuietIdle(late);
    await settle();
    expect(idle).toHaveLength(1);
    cancelLate();
    expect(idle).toHaveLength(0);
    giveIdleTime();
    expect(early).not.toHaveBeenCalled();
    expect(late).not.toHaveBeenCalled();
  });
});
