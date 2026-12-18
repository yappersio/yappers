import { isValidElement, type ReactElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { DeviceSnapshot, OwnDeviceReview } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { toast } from "../../shared/ui/overlay/toast";
import { DevicesStep } from "./RestoreOwner";

const testState = vi.hoisted(() => ({
  account: "a".repeat(64),
  hooks: null as DeviceHooks | null,
  liveDevices: [] as DeviceSnapshot[],
  passwordRequest: async (): Promise<string | null> => "",
  confirm: vi.fn(),
  acceptSnapshot: vi.fn(),
  restoreDeviceReview: vi.fn(),
  removeDevices: vi.fn(),
}));

vi.mock("react", async (original) => {
  const react = await original<typeof import("react")>();
  return {
    ...react,
    useState: (initial: unknown) => testState.hooks ? testState.hooks.state(initial) : react.useState(initial),
    useRef: (initial: unknown) => testState.hooks ? testState.hooks.ref(initial) : react.useRef(initial),
    useEffect: (effect: () => void | (() => void), deps?: readonly unknown[]) =>
      testState.hooks ? testState.hooks.effect(effect, deps) : react.useEffect(effect, deps),
  };
});
vi.mock("../../bridge/backend", async (original) => ({
  ...(await original<typeof import("../../bridge/backend")>()),
  restoreDeviceReview: () => testState.restoreDeviceReview(),
  removeDevices: (devices: { deviceId: string; deviceGeneration: number }[], secret?: string) =>
    testState.removeDevices(devices, secret),
}));
vi.mock("../../state/canonical/canonicalStore", async (original) => {
  const store = await original<typeof import("../../state/canonical/canonicalStore")>();
  const getState = () => ({
    loadState: { kind: "ready", snapshot: { account: {
      state: "ready", accountId: testState.account, devices: { items: testState.liveDevices }, contacts: [],
    } } },
    acceptSnapshot: testState.acceptSnapshot,
  });
  return {
    ...store,
    canonicalStore: { ...store.canonicalStore, getState },
    useCanonicalStore: (select: (state: ReturnType<typeof getState>) => unknown) => select(getState()),
  };
});
vi.mock("../../i18n/I18nProvider", async (original) => {
  const { enCatalog: catalog } = await import("../../i18n/catalogs/en");
  return {
    ...(await original<typeof import("../../i18n/I18nProvider")>()),
    useI18n: () => ({ messages: catalog, localeTag: "en" }),
  };
});
vi.mock("../lock/useRootPassword", () => ({
  useRootPassword: () => ({ request: () => testState.passwordRequest(), prompt: null }),
}));
vi.mock("../../shared/ui/overlay/useConfirm", async (original) => ({
  ...(await original<typeof import("../../shared/ui/overlay/useConfirm")>()),
  useConfirm: () => testState.confirm,
}));

const ACCOUNT = testState.account;
const text = enCatalog.devices.restore;

function snapshot(id: string, extra: Partial<DeviceSnapshot> = {}): DeviceSnapshot {
  return {
    deviceId: id, deviceGeneration: 1, status: "active", isLocal: false, irohEndpointId: null, name: id,
    platform: "linux", addedAtMs: null, lastActiveAtMs: 100, unused: true, unseenSinceRestore: false,
    inactive: false, ...extra,
  };
}

function review(id: string, extra: Partial<OwnDeviceReview> = {}): OwnDeviceReview {
  return {
    deviceId: id, deviceGeneration: 1, name: id, platform: "linux", lastSeenMs: 100,
    unused: true, unseenSinceRestore: false, inactive: false, ...extra,
  };
}

type AnyElement = ReactElement<Record<string, unknown>>;

interface DeviceProps {
  accountId: string;
  devices: OwnDeviceReview[];
  onDone(): void;
}

class DeviceHooks {
  private index = 0;
  private slots: unknown[] = [];
  private effectSlots = new Map<number, readonly unknown[]>();
  private cleanups = new Map<number, () => void>();
  private effects: (() => void | (() => void))[] = [];

  constructor(private props: DeviceProps) {}

  state(initial: unknown) {
    const index = this.index++;
    if (!(index in this.slots)) this.slots[index] = typeof initial === "function" ? initial() : initial;
    return [this.slots[index], (value: unknown) => {
      this.slots[index] = typeof value === "function" ? value(this.slots[index]) : value;
    }] as const;
  }

  ref(initial: unknown) {
    const index = this.index++;
    if (!(index in this.slots)) this.slots[index] = { current: initial };
    return this.slots[index];
  }

  effect(effect: () => void | (() => void), deps?: readonly unknown[]) {
    const index = this.index++;
    const previous = this.effectSlots.get(index);
    if (deps && previous?.length === deps.length && deps.every((value, i) => Object.is(value, previous[i]))) return;
    if (deps) this.effectSlots.set(index, deps);
    this.effects.push(() => {
      this.cleanups.get(index)?.();
      const cleanup = effect();
      if (cleanup) this.cleanups.set(index, cleanup);
      else this.cleanups.delete(index);
    });
  }

  render() {
    this.index = 0;
    this.effects = [];
    testState.hooks = this;
    try {
      return DevicesStep(this.props);
    } finally {
      testState.hooks = null;
      for (const effect of this.effects) effect();
    }
  }

  unmount() {
    for (const cleanup of this.cleanups.values()) cleanup();
  }
}

function elementsOf(node: unknown, found: AnyElement[] = []): AnyElement[] {
  if (Array.isArray(node)) {
    for (const child of node) elementsOf(child, found);
    return found;
  }
  if (!isValidElement(node)) return found;
  const element = node as AnyElement;
  found.push(element);
  for (const value of Object.values(element.props)) {
    if (Array.isArray(value) || isValidElement(value)) elementsOf(value, found);
  }
  return found;
}

function button(tree: AnyElement[], label: string): AnyElement {
  const found = tree.find((element) =>
    typeof element.props.onClick === "function" && element.props.children === label);
  if (found === undefined) throw new Error(`button ${label} not found`);
  return found;
}

function checkboxes(tree: AnyElement[]): AnyElement[] {
  return tree.filter((element) => typeof element.props.onCheckedChange === "function");
}

function textOf(node: unknown): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (!isValidElement(node)) return "";
  return textOf((node as AnyElement).props.children);
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

async function flush(times = 12) {
  for (let index = 0; index < times; index += 1) await Promise.resolve();
}

let hooks: DeviceHooks | null = null;

beforeEach(() => {
  testState.liveDevices = [];
  testState.passwordRequest = async () => "";
  testState.confirm.mockReset().mockResolvedValue({ status: "confirmed" });
  testState.acceptSnapshot.mockReset();
  testState.restoreDeviceReview.mockReset().mockResolvedValue([]);
  testState.removeDevices.mockReset().mockResolvedValue({
    revision: 1, snapshot: null, removed: 1, pending: 0, incomplete: false,
  });
  vi.spyOn(toast, "show").mockReturnValue("test-toast");
});

afterEach(() => {
  hooks?.unmount();
  hooks = null;
  vi.restoreAllMocks();
});

it("drops an automatic target whose fresh flags cleared after password entry and tells the user (#84)", async () => {
  const laptop = review("laptop");
  testState.liveDevices = [snapshot("laptop", { lastActiveAtMs: 100, unused: true })];
  const password = deferred<string | null>();
  testState.passwordRequest = () => password.promise;
  testState.restoreDeviceReview.mockResolvedValue([
    review("laptop", { lastSeenMs: 200, unused: false, unseenSinceRestore: false }),
    review("phone", { lastSeenMs: null, unused: true }),
  ]);
  const onDone = vi.fn();
  hooks = new DeviceHooks({ accountId: ACCOUNT, devices: [laptop], onDone });
  let tree = elementsOf(hooks.render());
  expect(checkboxes(tree)).toHaveLength(1);
  expect(checkboxes(tree)[0]?.props.checked).toBe(true);

  (button(tree, text.removeSelected(1)).props.onClick as () => void)();
  await flush();
  expect(testState.confirm).toHaveBeenCalledTimes(1);
  expect(testState.removeDevices).not.toHaveBeenCalled();
  expect(testState.restoreDeviceReview).not.toHaveBeenCalled();

  password.resolve("");
  await flush();
  expect(testState.restoreDeviceReview).toHaveBeenCalledTimes(1);
  expect(testState.removeDevices).not.toHaveBeenCalled();
  expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({
    tone: "warning", title: text.removeSkipped(1), dedupeKey: "restore-remove-skipped",
  }));
  expect(onDone).not.toHaveBeenCalled();

  tree = elementsOf(hooks.render());
  expect(checkboxes(tree)[0]?.props.checked).toBe(false);
});

it("removes only the devices confirmed when another row becomes eligible during confirmation (#84)", async () => {
  const laptop = review("laptop");
  const phone = review("phone", { lastSeenMs: 100, unused: false, unseenSinceRestore: false });
  testState.liveDevices = [
    snapshot("laptop", { lastActiveAtMs: 100, unused: true }),
    snapshot("phone", { lastActiveAtMs: 100, unused: false, unseenSinceRestore: false }),
  ];
  testState.confirm.mockImplementation(async () => {
    testState.liveDevices = [
      snapshot("laptop", { lastActiveAtMs: 100, unused: true }),
      snapshot("phone", { lastActiveAtMs: 200, unused: false, unseenSinceRestore: true }),
    ];
    return { status: "confirmed" };
  });
  testState.restoreDeviceReview.mockResolvedValue([
    review("laptop", { lastSeenMs: 200, unused: true }),
    review("phone", { lastSeenMs: 200, unused: false, unseenSinceRestore: true }),
  ]);
  hooks = new DeviceHooks({ accountId: ACCOUNT, devices: [laptop, phone], onDone: vi.fn() });
  let tree = elementsOf(hooks.render());
  expect(checkboxes(tree).map((box) => box.props.checked)).toEqual([true, false]);

  (button(tree, text.removeSelected(1)).props.onClick as () => void)();
  await flush();
  expect(testState.confirm).toHaveBeenCalledTimes(1);
  expect(testState.removeDevices).toHaveBeenCalledWith(
    [{ deviceId: "laptop", deviceGeneration: 1 }],
    undefined,
  );
});

it("preserves a deliberate removal through the fresh post-password check (#84)", async () => {
  const phone = review("phone", { lastSeenMs: null, unused: false, unseenSinceRestore: false });
  testState.liveDevices = [snapshot("phone", { lastActiveAtMs: null, unused: false })];
  testState.restoreDeviceReview.mockResolvedValue([
    review("phone", { lastSeenMs: 300, unused: false, unseenSinceRestore: false }),
  ]);
  hooks = new DeviceHooks({ accountId: ACCOUNT, devices: [phone], onDone: vi.fn() });
  let tree = elementsOf(hooks.render());
  (checkboxes(tree)[0]?.props.onCheckedChange as (checked: boolean) => void)(true);
  tree = elementsOf(hooks.render());

  (button(tree, text.removeSelected(1)).props.onClick as () => void)();
  await flush();
  expect(testState.restoreDeviceReview).toHaveBeenCalledTimes(1);
  expect(testState.removeDevices).toHaveBeenCalledWith(
    [{ deviceId: "phone", deviceGeneration: 1 }],
    undefined,
  );
  expect(toast.show).not.toHaveBeenCalledWith(expect.objectContaining({ dedupeKey: "restore-remove-skipped" }));
});

it("numbers unnamed restore devices from the full account roster, including a hidden removed device (#76/#84)", async () => {
  const removed = snapshot("a".repeat(32), { status: "revoked", name: null });
  const second = snapshot("b".repeat(32), { name: null });
  const third = snapshot("c".repeat(32), { name: null });
  testState.liveDevices = [
    snapshot("0".repeat(32), { isLocal: true, name: "This phone", unused: false }),
    removed,
    second,
    third,
  ];
  hooks = new DeviceHooks({
    accountId: ACCOUNT,
    devices: [
      review(second.deviceId, { name: null, unused: true }),
      review(third.deviceId, { name: null, unused: true }),
    ],
    onDone: vi.fn(),
  });
  const labels = checkboxes(elementsOf(hooks.render())).map((box) => textOf(box.props.label));
  expect(labels[0]).toContain("Another device 2 · Linux");
  expect(labels[1]).toContain("Another device 3 · Linux");
});

it("uses neutral wording when a target is revoked remotely during the password prompt (#84)", async () => {
  const laptop = review("laptop");
  testState.liveDevices = [snapshot("laptop", { lastActiveAtMs: 100, unused: true })];
  const password = deferred<string | null>();
  testState.passwordRequest = () => password.promise;
  // Another administrator revoked the device while the password prompt was open.
  testState.restoreDeviceReview.mockResolvedValue([]);
  hooks = new DeviceHooks({ accountId: ACCOUNT, devices: [laptop], onDone: vi.fn() });
  const tree = elementsOf(hooks.render());
  (button(tree, text.removeSelected(1)).props.onClick as () => void)();
  await flush();
  password.resolve("");
  await flush();

  expect(testState.removeDevices).not.toHaveBeenCalled();
  expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({
    tone: "warning",
    title: text.removeSkipped(1),
    dedupeKey: "restore-remove-skipped",
  }));
  expect(text.removeSkipped(1)).not.toMatch(/seen again|come online|online/i);
});

it("keeps explicit failed-removal retries separate from the recheck (#84)", async () => {
  const laptop = review("laptop");
  testState.liveDevices = [snapshot("laptop", { removal: "failed" })];
  testState.restoreDeviceReview.mockResolvedValue([
    review("laptop", { lastSeenMs: 300, unused: false, unseenSinceRestore: false }),
  ]);
  hooks = new DeviceHooks({ accountId: ACCOUNT, devices: [laptop], onDone: vi.fn() });
  const tree = elementsOf(hooks.render());
  (button(tree, enCatalog.devices.retryRemoval(1)).props.onClick as () => void)();
  await flush();

  expect(testState.restoreDeviceReview).not.toHaveBeenCalled();
  expect(testState.removeDevices).toHaveBeenCalledWith(
    [{ deviceId: "laptop", deviceGeneration: 1 }],
    undefined,
  );
});
