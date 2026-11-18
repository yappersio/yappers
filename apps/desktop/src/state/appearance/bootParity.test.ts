import { describe, expect, it, vi } from "vitest";

import { BOOT_APPEARANCE_TEMPLATE, renderBootAppearance } from "../../../scripts/boot-appearance.mjs";
import {
  applyAppearanceToDocument,
  MEDIA_QUERIES,
  readAppearanceEnv,
  type AppearanceEnv,
} from "../../shared/theme/applyAppearance";
import { LOOK_IDS } from "../../shared/theme/experiences";
import { readStoredTheme, themeStateStore } from "../../shared/theme/themeState";
import {
  APPEARANCE_STORAGE_KEY,
  DEFAULT_APPEARANCE,
  parseAppearance,
  type AppearanceDocument,
} from "./appearanceSchema";
import { readAppearanceWithState } from "./appearanceStorage";
import { ACTIVE_SLOT_KEY, accountStorage } from "../../shared/storage/scopedStorage";
import { resolveLook } from "./resolveLook";

/**
 * The open account's slot, mirrored before the app's modules load, as the host
 * mirrors it before it loads the page: the app reads its appearance through
 * `accountStorage` (`a.<slot>.hub.appearance.v5`) and the boot script must read
 * the same key.
 */
const SLOT = vi.hoisted(() => {
  const slot = "0123456789abcdef";
  const mirror = { getItem: (key: string) => (key === "yappers.active-slot.v1" ? slot : null) };
  Object.defineProperty(globalThis, "localStorage", { value: mirror, configurable: true, writable: true });
  return slot;
});
const MIRROR = { [ACTIVE_SLOT_KEY]: SLOT };
const STORED_KEY = `a.${SLOT}.${APPEARANCE_STORAGE_KEY}`;
const THEME_STORED_KEY = `a.${SLOT}.hub.theme.v1`;

/** The page's storage holding the slot mirror and, when given, the account's appearance document. */
function pageStorage(stored: string | null, key = STORED_KEY): FakeStorage {
  return new FakeStorage(stored === null ? MIRROR : { ...MIRROR, [key]: stored });
}

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const BOOT_SOURCE = renderBootAppearance(BOOT_APPEARANCE_TEMPLATE, LOOK_IDS);

/** A Storage whose stored items are its own enumerable properties, like the real one. */
class FakeStorage implements Storage {
  [name: string]: unknown;

  constructor(entries: Record<string, string>) {
    for (const [key, value] of Object.entries(entries)) this.setItem(key, value);
  }

  get length(): number {
    return Object.keys(this).length;
  }

  key(index: number): string | null {
    return Object.keys(this)[index] ?? null;
  }

  getItem(key: string): string | null {
    return Object.prototype.hasOwnProperty.call(this, key) ? String(this[key]) : null;
  }

  setItem(key: string, value: string): void {
    this[key] = String(value);
  }

  removeItem(key: string): void {
    delete this[key];
  }

  clear(): void {
    for (const key of Object.keys(this)) delete this[key];
  }

  entries(): Record<string, string> {
    return Object.fromEntries(Object.keys(this).map((key) => [key, String(this[key])]));
  }
}

interface FakeRoot {
  classes: Set<string>;
  dataset: Record<string, string>;
  props: Map<string, string>;
  colorScheme: string;
  element: HTMLElement;
}

function fakeRoot(): FakeRoot {
  const classes = new Set<string>(["legacy-class", "hub-exp-relay", "hub-look-relay-dark"]);
  const dataset: Record<string, string> = {};
  const props = new Map<string, string>();
  const root: FakeRoot = { classes, dataset, props, colorScheme: "", element: undefined! };
  const element = {
    classList: {
      add: (...names: string[]) => names.forEach((name) => classes.add(name)),
      remove: (name: string) => classes.delete(name),
      [Symbol.iterator]: () => classes.values(),
    },
    dataset,
    style: {
      set colorScheme(value: string) {
        root.colorScheme = value;
      },
      setProperty: (name: string, value: string) => props.set(name, value),
      removeProperty: (name: string) => {
        props.delete(name);
        return "";
      },
    },
    ownerDocument: { documentElement: null },
  };
  root.element = element as unknown as HTMLElement;
  return root;
}

function runBoot(storage: FakeStorage, env: AppearanceEnv): FakeRoot {
  const root = fakeRoot();
  const active = new Set<string>();
  if (env.prefersDark) active.add(MEDIA_QUERIES.dark);
  if (env.reducedMotion) active.add(MEDIA_QUERIES.reducedMotion);
  if (env.reducedTransparency) active.add(MEDIA_QUERIES.reducedTransparency);
  if (env.forcedColors) active.add(MEDIA_QUERIES.forcedColors);
  const fakeWindow = {
    localStorage: storage,
    matchMedia: (query: string) => ({ matches: active.has(query) }),
    devicePixelRatio: env.dpr,
  };
  new Function("window", "document", BOOT_SOURCE)(fakeWindow, { documentElement: root.element });
  return root;
}

/** The app's own read, through the open account's storage over `storage`. */
function runApp(storage: FakeStorage, env: AppearanceEnv): FakeRoot {
  const root = fakeRoot();
  globalThis.localStorage = storage;
  themeStateStore.setState({
    installed: readStoredTheme(accountStorage),
    preview: null,
    saveFailed: false,
  });
  const { document } = readAppearanceWithState();
  const effective = applyAppearanceToDocument(document, env, root.element);
  expect(effective.look).toBe(resolveLook(document.selection, env.prefersDark));
  return root;
}

function snapshot(root: FakeRoot) {
  return {
    classes: [...root.classes].sort(),
    dataset: root.dataset,
    colorScheme: root.colorScheme,
    background: root.element.style.backgroundColor,
    props: [...root.props.entries()].sort(([a], [b]) => a.localeCompare(b)),
  };
}

const doc = (patch: Partial<AppearanceDocument>): string =>
  JSON.stringify({ ...DEFAULT_APPEARANCE, ...patch });

const STORED: Array<[string, string | null]> = [
  ["absent", null],
  ["default", doc({})],
  ["fixed threshold", doc({ selection: { kind: "fixed", look: "terminal-dark" } })],
  ["threshold at night", doc({ selection: { kind: "auto", day: "sky-light", night: "terminal-dark" } })],
  ["fixed relay", doc({ selection: { kind: "fixed", look: "relay-dark" } })],
  ["match windows sky", doc({ selection: { kind: "auto", day: "sky-light", night: "sky-dark" } })],
  ["day and night lens and pixel", doc({ selection: { kind: "auto", day: "lens-light", night: "pixel-dark" } })],
  [
    "every preference changed",
    doc({
      selection: { kind: "fixed", look: "lens-light" },
      schemePreference: "light",
      material: "tinted",
      motion: "reduced",
      portals: "quick",
      ambient: "low",
      density: "compact",
      autoTuned: { material: true, ambient: false },
      pickedAt: 1_758_800_000_000,
    }),
  ],
  ["full motion, solid material", doc({ motion: "full", material: "solid", portals: "off" })],
  ["unknown key", JSON.stringify({ ...DEFAULT_APPEARANCE, theme: "dark" })],
  ["unknown look", doc({ selection: { kind: "fixed", look: "aurora-dark" as "sky-light" } })],
  ["wrong type", JSON.stringify({ ...DEFAULT_APPEARANCE, pickedAt: "yesterday" })],
  ["infinite pickedAt", JSON.stringify({ ...DEFAULT_APPEARANCE, pickedAt: 1e400 })],
  ["missing key", JSON.stringify({ ...DEFAULT_APPEARANCE, density: undefined })],
  ["selection with an extra key", doc({ selection: { kind: "fixed", look: "sky-dark", day: "sky-light" } as never })],
  ["auto tuned with an extra key", doc({ autoTuned: { material: true, ambient: true, motion: true } as never })],
  ["auto tuned not boolean", doc({ autoTuned: { material: 1, ambient: false } as never })],
  ["version 2", JSON.stringify({ ...DEFAULT_APPEARANCE, version: 2 })],
  ["version 3", JSON.stringify({ ...DEFAULT_APPEARANCE, version: 3 })],
  ["version 4", JSON.stringify({ ...DEFAULT_APPEARANCE, version: 4 })],
  ["version 1", JSON.stringify({ ...DEFAULT_APPEARANCE, version: 1 })],
  ["array", "[]"],
  ["null", "null"],
  ["not JSON", "{\"version\":1,"],
  ["oversized", doc({}).replace("{", `{${" ".repeat(2_100)}`)],
  ["array kind", doc({ selection: { kind: ["fixed"], look: "relay-dark" } as never })],
  ["array kind, auto", doc({ selection: { kind: ["auto"], day: "relay-dark", night: "relay-dark" } as never })],
];

const ENVS: AppearanceEnv[] = [];
for (let mask = 0; mask < 16; mask += 1) {
  for (const dpr of [1, 1.25, 1.5, 2]) {
    ENVS.push({
      prefersDark: (mask & 1) !== 0,
      reducedMotion: (mask & 2) !== 0,
      reducedTransparency: (mask & 4) !== 0,
      forcedColors: (mask & 8) !== 0,
      dpr,
    });
  }
}

describe("boot-appearance.js parity with the app", () => {
  it("keeps the single pre-paint script under 2.5 KiB", () => {
    const html = readFileSync(new URL("../../../index.html", import.meta.url), "utf8");
    const classic = [...html.matchAll(/<script\b([^>]*)>/g)]
      .filter(([, attributes]) => !attributes.includes('type="module"'));
    expect(classic.map(([, attributes]) => attributes.trim()))
      .toEqual(['src="/boot-appearance.js"']);
    // B1 adds the installed theme's colours; the optional structure choices
    // apply at mount, so the script stays inside the design system's cap.
    expect(new TextEncoder().encode(BOOT_SOURCE).byteLength).toBeLessThanOrEqual(2_560);
  });

  for (const [name, stored] of STORED) {
    it(`applies the same look for "${name}" under every media combination and scale`, () => {
      for (const env of ENVS) {
        const boot = snapshot(runBoot(pageStorage(stored), env));
        const app = snapshot(runApp(pageStorage(stored), env));
        expect(boot, `${name} ${JSON.stringify(env)}`).toEqual(app);
        expect(boot.classes).toContain("legacy-class");
      }
    });
  }

  const themeFile = (patch: Record<string, unknown> = {}): string => JSON.stringify({
    format: 1,
    name: "Parity",
    author: "Tests",
    base: "terminal",
    scheme: "dark",
    colours: { "--hub-bg-window": "#101010", "--hub-text-primary": "#f5f5f5" },
    ...patch,
  });
  const activeThreshold = doc({ selection: { kind: "fixed", look: "terminal-dark" } });

  // The optional structure choices are written at mount (themePaints.ts), not
  // before paint: the pre-paint script's cap does not carry a second map.
  for (const [name, storedTheme] of [
    ["active", themeFile()],
    ["for another look", themeFile({ base: "sky", scheme: "light" })],
    ["with a forbidden value", themeFile({ colours: { "--hub-bg-window": "url(https://example.test/x)" } })],
    ["with malformed JSON", "{\"format\":1,"],
    ["oversized", themeFile().replace("{", `{${" ".repeat(16_400)}`)],
  ] as const) {
    it(`applies the theme "${name}" the same way before and after mount`, () => {
      for (const env of [ENVS[0], ENVS[5], ENVS[12]]) {
        const storage = new FakeStorage({
          ...MIRROR,
          [STORED_KEY]: activeThreshold,
          [THEME_STORED_KEY]: storedTheme,
        });
        expect(snapshot(runBoot(storage, env)), name).toEqual(snapshot(runApp(storage, env)));
      }
    });
  }

  it("accepts exactly the documents parseAppearance accepts", () => {
    for (const [, stored] of STORED) {
      if (stored === null) continue;
      let parsed: AppearanceDocument | null = null;
      try {
        parsed = new TextEncoder().encode(stored).byteLength <= 2_048 ? parseAppearance(JSON.parse(stored)) : null;
      } catch {
        parsed = null;
      }
      const lightEnv: AppearanceEnv = { ...ENVS[0], prefersDark: false };
      const boot = runBoot(pageStorage(stored), lightEnv);
      const expected = runApp(pageStorage(parsed === null ? null : JSON.stringify(parsed)), lightEnv);
      expect(snapshot(boot)).toEqual(snapshot(expected));
    }
  });

  it("does not read a version 1 document under its old key", () => {
    const v1 = { ...DEFAULT_APPEARANCE, version: 1,
      selection: { kind: "fixed", look: "relay-dark" } };
    const storage = pageStorage(JSON.stringify(v1), `a.${SLOT}.hub.appearance.v1`);
    const defaults = snapshot(runApp(pageStorage(null), ENVS[0]));
    expect(snapshot(runBoot(storage, ENVS[0]))).toEqual(defaults);
  });

  it("does not read the frozen v2 document or overwrite its key", () => {
    const stored = JSON.stringify({ ...DEFAULT_APPEARANCE, version: 2 });
    const storage = pageStorage(stored, `a.${SLOT}.hub.appearance.v2`);
    expect(snapshot(runBoot(storage, ENVS[0])))
      .toEqual(snapshot(runBoot(pageStorage(null), ENVS[0])));
    expect(storage.getItem(`a.${SLOT}.hub.appearance.v2`)).toBe(stored);
  });

  it("never writes the document itself", () => {
    const storage = pageStorage(null);
    runBoot(storage, ENVS[0]);
    expect(storage.entries()).toEqual(MIRROR);
  });

  const terminal = doc({ selection: { kind: "fixed", look: "terminal-dark" } });
  const terminalOnScreen = () => snapshot(runApp(pageStorage(terminal), ENVS[0]));
  const defaultsOnScreen = () => snapshot(runApp(pageStorage(null), ENVS[0]));

  it("reads the open account's document, as the app does", () => {
    expect(snapshot(runBoot(pageStorage(terminal), ENVS[0]))).toEqual(terminalOnScreen());
    expect(terminalOnScreen()).not.toEqual(defaultsOnScreen());
  });

  it("never reads a document under the shared, unprefixed key", () => {
    const storage = pageStorage(terminal, APPEARANCE_STORAGE_KEY);
    expect(snapshot(runBoot(storage, ENVS[0]))).toEqual(defaultsOnScreen());
  });

  it("never reads another account's document", () => {
    const storage = pageStorage(terminal, `a.fedcba9876543210.${APPEARANCE_STORAGE_KEY}`);
    expect(snapshot(runBoot(storage, ENVS[0]))).toEqual(defaultsOnScreen());
  });

  it.each(["0123456789abcde", "0123456789ABCDEF", "../x", null])(
    "paints the default look under the mirror value %j",
    (mirror) => {
      const entries: Record<string, string> = { [`a.${mirror}.${APPEARANCE_STORAGE_KEY}`]: terminal };
      if (mirror !== null) entries[ACTIVE_SLOT_KEY] = mirror;
      expect(snapshot(runBoot(new FakeStorage(entries), ENVS[0]))).toEqual(defaultsOnScreen());
    },
  );
});

describe("boot-appearance.js against a hostile platform", () => {
  function bootWith(fakeWindow: object): FakeRoot {
    const root = fakeRoot();
    new Function("window", "document", BOOT_SOURCE)(fakeWindow, { documentElement: root.element });
    return root;
  }
  const defaults = () => snapshot(runApp(pageStorage(null), ENVS[0]));

  it("a localStorage getter that throws gives the defaults", () => {
    const root = bootWith({
      get localStorage(): Storage {
        throw new Error("SecurityError");
      },
      matchMedia: () => ({ matches: false }),
      devicePixelRatio: 1,
    });
    expect(snapshot(root)).toEqual(defaults());
  });

  it("a matchMedia that throws reads every query as not matching", () => {
    const root = bootWith({
      localStorage: pageStorage(null),
      matchMedia: () => {
        throw new Error("unsupported");
      },
      devicePixelRatio: 1,
    });
    expect(snapshot(root)).toEqual(defaults());
  });

  it.each([0, Number.NaN, Number.POSITIVE_INFINITY, -1])("a device pixel ratio of %s becomes 1", (dpr) => {
    const root = bootWith({ localStorage: new FakeStorage({}), matchMedia: () => ({ matches: false }), devicePixelRatio: dpr });
    expect(root.props.get("--hub-dpr")).toBe("1");
    // The app reads the ratio through readAppearanceEnv, which makes the same correction.
    const env = readAppearanceEnv({ matchMedia: () => ({ matches: false }), devicePixelRatio: dpr } as unknown as Window);
    expect(env.dpr).toBe(1);
  });
});
