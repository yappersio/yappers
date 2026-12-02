import { describe, expect, it, vi } from "vitest";
import source from "../src-tauri/src/webxdc/webxdc.js?raw";

type Theme = { look: string; scheme: string; vars: Record<string, string> };
type Page = {
  webxdc: { yappers: { theme: { look: string; scheme: string } | null; onThemeChange(listener: (theme: unknown) => void): () => void } };
  __webxdcTheme?: (theme: Theme) => void;
};

/** A root element that records what the page sets on it. */
function fakeRoot() {
  const properties: Record<string, string> = {};
  const attributes: Record<string, string> = {};
  return {
    properties,
    attributes,
    element: {
      style: {
        setProperty: (name: string, value: string) => {
          properties[name] = value;
        },
        colorScheme: "",
      },
      setAttribute: (name: string, value: string) => {
        attributes[name] = value;
      },
    },
  };
}

function load(theme?: Theme) {
  const root = fakeRoot();
  const window = {
    __WEBXDC_INITIAL__: {
      selfAddr: "a".repeat(64),
      selfName: "me",
      context: "dm",
      canWrite: true,
      local: {},
      storageQuotaBytes: 5 * 1024 * 1024,
      ...(theme === undefined ? {} : { theme }),
    },
    ipc: { postMessage: () => undefined },
  };
  vi.stubGlobal("document", { documentElement: root.element });
  new Function("window", source)(window);
  vi.unstubAllGlobals();
  return { page: window as unknown as Page, root };
}

const HORIZON: Theme = { look: "horizon", scheme: "dark", vars: { accent: "#8fd1ff", bg: "#0f1724" } };

describe("the Yappers theme in a Yapp", () => {
  it("is set on the root before the Yapp's own code runs, for a Yapp that asked", () => {
    const { page, root } = load(HORIZON);
    expect(root.properties).toEqual({ "--yp-accent": "#8fd1ff", "--yp-bg": "#0f1724" });
    expect(root.attributes).toEqual({ "data-yp-look": "horizon", "data-yp-scheme": "dark" });
    expect(root.element.style.colorScheme).toBe("dark");
    expect(page.webxdc.yappers.theme).toEqual({ look: "horizon", scheme: "dark" });
  });

  it("follows a look change and tells the listeners", () => {
    const { page, root } = load(HORIZON);
    const heard: unknown[] = [];
    const stop = page.webxdc.yappers.onThemeChange((theme) => heard.push(theme));
    vi.stubGlobal("document", { documentElement: root.element });
    page.__webxdcTheme!({ look: "sky", scheme: "light", vars: { accent: "#2f6fdb" } });
    expect(root.properties["--yp-accent"]).toBe("#2f6fdb");
    expect(root.element.style.colorScheme).toBe("light");
    expect(heard).toEqual([{ look: "sky", scheme: "light" }]);
    stop();
    page.__webxdcTheme!({ look: "lens", scheme: "dark", vars: {} });
    vi.unstubAllGlobals();
    expect(heard).toHaveLength(1);
  });

  it("never reaches a Yapp that did not ask, even one that plants its own hook", () => {
    const { page, root } = load();
    expect(page.webxdc.yappers.theme).toBeNull();
    // The host's hook is locked in place before the Yapp runs: a planted one never replaces it.
    const planted = vi.fn();
    try {
      (page as unknown as Record<string, unknown>).__webxdcTheme = planted;
    } catch {
      // Strict code throws on the locked property; either way the hook stays the host's.
    }
    vi.stubGlobal("document", { documentElement: root.element });
    page.__webxdcTheme!(HORIZON);
    vi.unstubAllGlobals();
    expect(planted).not.toHaveBeenCalled();
    expect(root.properties).toEqual({});
    expect(page.webxdc.yappers.theme).toBeNull();
    expect(typeof page.webxdc.yappers.onThemeChange(() => undefined)).toBe("function");
  });
});
