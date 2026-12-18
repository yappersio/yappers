import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { webxdcIcon } from "../../bridge/webxdcBridge";
import { WebxdcAppIcon } from "./WebxdcCard";
import { loadYappIcon, resetYappIcons, YAPP_ICON_CACHE_MAX_ENTRIES, yappIconKey, type YappIconSource } from "./yappIcon";

vi.mock("../../bridge/webxdcBridge", () => ({ webxdcIcon: vi.fn() }));

const HASH = "c".repeat(64);
const held: YappIconSource = { kind: "held", id: "a".repeat(64) };
const message: YappIconSource = { kind: "instance", instance: "1".repeat(32), iconHash: HASH };

beforeEach(() => {
  resetYappIcons();
  vi.mocked(webxdcIcon).mockReset();
});

describe("the Yapp icon loader", () => {
  it("makes one host call for any number of asks of the same icon, in flight or after", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue({ mime: "image/png", base64: "AAAA" });
    const asks = await Promise.all([loadYappIcon(held), loadYappIcon(held), loadYappIcon(held)]);
    expect(asks).toEqual(Array(3).fill("data:image/png;base64,AAAA"));
    expect(await loadYappIcon(held)).toBe("data:image/png;base64,AAAA");
    expect(webxdcIcon).toHaveBeenCalledTimes(1);
    expect(webxdcIcon).toHaveBeenCalledWith(held);
  });

  it("shares one picture between instances that claim the same icon hash", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue({ mime: "image/jpeg", base64: "BBBB" });
    const other: YappIconSource = { kind: "instance", instance: "2".repeat(32), iconHash: HASH };
    expect(yappIconKey(message)).toBe(yappIconKey(other));
    await loadYappIcon(message);
    await loadYappIcon(other);
    expect(webxdcIcon).toHaveBeenCalledTimes(1);
    expect(webxdcIcon).toHaveBeenCalledWith({ kind: "instance", instance: "1".repeat(32) });
  });

  it("keeps a Yapp without an icon as none, and asks the host once", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue(null);
    expect(await loadYappIcon(held)).toBeNull();
    expect(await loadYappIcon(held)).toBeNull();
    expect(webxdcIcon).toHaveBeenCalledTimes(1);
  });

  it("never calls the host for an instance that claims no icon", async () => {
    const none: YappIconSource = { kind: "instance", instance: "1".repeat(32), iconHash: null };
    expect(yappIconKey(none)).toBeNull();
    expect(await loadYappIcon(none)).toBeNull();
    expect(webxdcIcon).not.toHaveBeenCalled();
  });

  it("answers none for a failed read and asks again next time", async () => {
    vi.mocked(webxdcIcon).mockRejectedValueOnce(new Error("webxdc_bundle_missing"));
    expect(await loadYappIcon(message)).toBeNull();
    vi.mocked(webxdcIcon).mockResolvedValueOnce({ mime: "image/png", base64: "CCCC" });
    expect(await loadYappIcon(message)).toBe("data:image/png;base64,CCCC");
    expect(webxdcIcon).toHaveBeenCalledTimes(2);
  });

  it("bounds settled icons as an LRU and only shares in-flight calls", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue({ mime: "image/png", base64: "AAAA" });
    const oldest: YappIconSource = { kind: "held", id: "0".repeat(64) };
    const newest: YappIconSource = {
      kind: "held",
      id: YAPP_ICON_CACHE_MAX_ENTRIES.toString(16).padStart(64, "0"),
    };
    for (let index = 0; index <= YAPP_ICON_CACHE_MAX_ENTRIES; index += 1) {
      await loadYappIcon({ kind: "held", id: index.toString(16).padStart(64, "0") });
    }
    const calls = vi.mocked(webxdcIcon).mock.calls.length;
    expect(calls).toBe(YAPP_ICON_CACHE_MAX_ENTRIES + 1);
    await loadYappIcon(oldest);
    expect(webxdcIcon).toHaveBeenCalledTimes(calls + 1);
    await loadYappIcon(newest);
    expect(webxdcIcon).toHaveBeenCalledTimes(calls + 1);
  });
});

describe("the Yapp mark", () => {
  it("draws the generic mark with no icon source, an unclaimed icon or one not read yet", () => {
    for (const icon of [undefined, { kind: "instance", instance: "1".repeat(32), iconHash: null } as const, held]) {
      const html = renderToStaticMarkup(<WebxdcAppIcon size="sm" icon={icon} />);
      expect(html).toContain("<svg");
      expect(html).not.toContain("<img");
      expect(html).not.toContain("data-icon");
    }
  });

  it("draws the Yapp's own icon, decorative, in the same tile once it is read", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue({ mime: "image/png", base64: "AAAA" });
    await loadYappIcon(held);
    const html = renderToStaticMarkup(<WebxdcAppIcon size="sm" icon={held} />);
    expect(html).toContain('src="data:image/png;base64,AAAA"');
    expect(html).toContain('alt=""');
    expect(html).toContain('data-size="sm"');
    expect(html).toContain('data-icon="own"');
    expect(html).not.toContain("<svg");
  });

  it("keeps the generic mark for a Yapp whose read answered none", async () => {
    vi.mocked(webxdcIcon).mockResolvedValue(null);
    await loadYappIcon(held);
    const html = renderToStaticMarkup(<WebxdcAppIcon icon={held} />);
    expect(html).toContain("<svg");
    expect(html).not.toContain("<img");
  });
});
