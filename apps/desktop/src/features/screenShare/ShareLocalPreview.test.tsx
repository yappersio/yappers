import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { ShareLocalPreview, ShareSourceCard } from "./ShareLocalPreview";
import { followPreview, previewPixels } from "./previewPixels";

describe("local screen tile", () => {
  it("keeps one read in flight and discards late replies across hiding and stopping", async () => {
    vi.useFakeTimers();
    try {
      const page = Object.assign(new EventTarget(), { hidden: false });
      const sample = { surface: "window" as const, title: "Game", width: 800, height: 600, number: null, nv12: null };
      let finish!: (value: typeof sample) => void;
      const read = vi.fn(() => new Promise<typeof sample>(resolve => { finish = resolve; }));
      const show = vi.fn();
      const stop = followPreview(read, show, true, page);
      await vi.advanceTimersByTimeAsync(3000);
      expect(read).toHaveBeenCalledTimes(1);
      page.hidden = true;
      page.dispatchEvent(new Event("visibilitychange"));
      finish(sample);
      await vi.advanceTimersByTimeAsync(3000);
      expect(show).toHaveBeenCalledExactlyOnceWith(null);
      page.hidden = false;
      page.dispatchEvent(new Event("visibilitychange"));
      finish(sample);
      await vi.advanceTimersByTimeAsync(1000);
      expect(show).toHaveBeenLastCalledWith(sample);
      expect(read).toHaveBeenCalledTimes(3);
      stop();
      finish(sample);
      await vi.advanceTimersByTimeAsync(3000);
      expect(show).toHaveBeenCalledTimes(2);
      expect(read).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("has a visible, localized card without any video while native capture starts", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="tr" systemLanguages={["tr"]}>
        <ShareLocalPreview stream={null} surface="window" label="Ekranını paylaşıyorsun" />
      </I18nProvider>,
    );
    expect(html).not.toContain("<video");
    expect(html).toContain("Pencere");
    expect(html).toContain("Canlı");
  });

  it("names the actual window or numbered monitor and handles an unnamed system pick", () => {
    const card = (surface: "monitor" | "window", title: string, number: number | null) =>
      renderToStaticMarkup(
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ShareSourceCard source={{ surface, title, number, width: 1600, height: 900 }} />
        </I18nProvider>,
      );
    expect(card("window", "Godot <Game>", null)).toContain("Godot &lt;Game&gt;");
    expect(card("monitor", "", 2)).toContain("Screen 2");
    const system = card("window", "", null);
    expect(system).toContain("Window");
    expect(system).toContain("1600×900");
    expect(system).toContain("Live");
  });

  it("keeps the web capture muted and covered until a picture plays", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ShareLocalPreview stream={{} as MediaStream} surface="monitor" label="My screen" />
      </I18nProvider>,
    );
    expect(html).toMatch(/<video[^>]*\bmuted\b/u);
    expect(html).toContain("data-empty");
    expect(html).toContain("Screen");
  });

  it("discards black or incomplete native pictures and converts NV12 studio levels", () => {
    const plane = 256 * 144;
    const bytes = new Uint8Array(plane * 3 / 2).fill(128);
    bytes.fill(16, 0, plane);
    expect(previewPixels(bytes)).toBeNull();
    expect(previewPixels(bytes.subarray(1))).toBeNull();
    bytes[0] = 235;
    const rgba = previewPixels(bytes)!;
    expect([...rgba.slice(0, 8)]).toEqual([255, 255, 255, 255, 0, 0, 0, 255]);
    bytes[0] = 63;
    bytes[plane] = 102;
    bytes[plane + 1] = 240;
    expect(previewPixels(bytes)![0]).toBeGreaterThan(250);
  });
});
