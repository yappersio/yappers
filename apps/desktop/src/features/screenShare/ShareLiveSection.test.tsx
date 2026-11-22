import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked, parseMarkup, textContent } from "../../test/markup";

import { ShareLiveView } from "./ShareLiveSection";

type LiveShare = Parameters<typeof ShareLiveView>[0]["share"];

const LIVE: LiveShare = {
  phase: "live",
  quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
  encoding: {
    codec: "h264_annexb",
    width: 1_920,
    height: 1_080,
    fps: 30,
    bitrateBps: 2_500_000,
    hardware: true,
  },
  viewers: [],
  changing: false,
  preview: null,
  sound: false,
  soundAvailable: false,
};

const AIKO: StreamPeer = { accountId: "a".repeat(64), deviceId: "1".repeat(64) };
const KENJI: StreamPeer = { accountId: "b".repeat(64), deviceId: "2".repeat(64) };

const NAMES: Record<string, string> = {
  [AIKO.accountId]: "Aiko Tanaka",
  [KENJI.accountId]: "Kenji Sato",
};

function render(
  share: Partial<LiveShare> = {},
  locale: "en" | "tr" = "en",
  showPreview = true,
  collapsed = false,
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ShareLiveView
        share={{ ...LIVE, ...share }}
        nameOf={(accountId) => NAMES[accountId] ?? accountId}
        previewLabel="Preview of what you share"
        showPreview={showPreview}
        collapsed={collapsed}
        onToggleCollapsed={() => {}}
        onStop={() => {}}
        onChangeSource={() => {}}
        onQuality={() => {}}
        onBestFor={() => {}}
        onSound={() => {}}
      />
    </I18nProvider>,
  );
}

const STOP = "Stop sharing your screen";
const CHANGE_SOURCE = "Choose another screen or window to share";

function words(html: string): string {
  return textContent(parseMarkup(html));
}

describe("ShareLiveView", () => {
  it("offers Stats beside Quality while live", () => {
    const html = render({
      stats: [{
        path: { kind: "page" },
        track: "screen",
        encoding: 0,
        captureFps: 30,
        delivered: { width: 1_920, height: 1_080 },
        asked: { width: 1_920, height: 1_080 },
        encodeFps: 30,
        repeatedFps: 0,
        sentFps: 30,
        encodeMs: 4,
        bitrateBps: 2_500_000,
        keyframes: 1,
        droppedEncoderQueue: 0,
        droppedPipeline: 0,
        droppedHost: 0,
        bitsPerPixel: 0.04,
      }],
    });
    expect(byRole(html, "button", "Stats")).not.toBeNull();
  });

  it("says the reader is sharing, and at which quality, without naming the surface", () => {
    const html = render();
    expect(byRole(html, "img", "You're sharing")).not.toBeNull();
    expect(hasPart(html, "live-badge", "dot")).toBe(true);
    expect(byRole(html, "status")?.attrs["data-part"]).toBe("status");
    expect(words(html)).not.toContain("Screen");
    expect(words(html)).toContain("1080p \u00b7 30 fps");
    expect(words(html)).not.toContain("Window");
  });

  it("stops, changes the source and changes the quality from one panel", () => {
    const html = render();
    expect(byRole(html, "button", STOP)).not.toBeNull();
    expect(byRole(html, "button", CHANGE_SOURCE)).not.toBeNull();
    expect(byRole(html, "button", "Stream quality")).not.toBeNull();
  });

  it("shows the local preview as a muted video, empty until the capture is there", () => {
    const html = render();
    expect(html).toContain('data-scope="share-preview"');
    expect(html).toMatch(/<video[^>]*\bmuted\b/u);
    expect(html).toContain("data-empty");
  });

  it("folds to one compact row with the live dot, the count, Stop and the way back", () => {
    const html = render({}, "en", true, true);
    expect(html).toContain('data-collapsed=""');
    expect(hasPart(html, "share-live", "compact")).toBe(true);
    expect(hasPart(html, "share-live", "expanded")).toBe(false);
    expect(byRole(html, "img", "You're sharing")).not.toBeNull();
    expect(words(html)).toContain("Sharing");
    expect(byRole(html, "img", "Who is watching: Nobody is watching yet")).not.toBeNull();
    expect(byRole(html, "button", STOP)).not.toBeNull();
    expect(byRole(html, "button", "Show share details")).not.toBeNull();
    expect(byRole(html, "button", CHANGE_SOURCE)).toBeNull();
    expect(hasPart(html, "share-live", "preview")).toBe(false);
    expect(words(html)).not.toContain("fps");
  });

  it("unfolds to the whole card with the chevron that folds it again", () => {
    const html = render();
    expect(hasPart(html, "share-live", "expanded")).toBe(true);
    expect(hasPart(html, "share-live", "compact")).toBe(false);
    expect(byRole(html, "button", "Hide share details")).not.toBeNull();
    expect(byRole(html, "button", CHANGE_SOURCE)).not.toBeNull();
    expect(byRole(html, "button", STOP)).not.toBeNull();
  });

  it("writes the folded row in Turkish", () => {
    const html = render({}, "tr", true, true);
    expect(words(html)).toContain("Payla\u015f\u0131l\u0131yor");
    expect(byRole(html, "button", "Payla\u015f\u0131m ayr\u0131nt\u0131lar\u0131n\u0131 g\u00f6ster")).not.toBeNull();
    expect(byRole(html, "button", "Ekran payla\u015f\u0131m\u0131n\u0131 durdur")).not.toBeNull();
  });

  it("shows no preview where Rust captures natively, and the facts take the room", () => {
    const html = render({}, "en", false);
    expect(html).not.toContain('data-scope="share-preview"');
    expect(html).toContain('data-preview="none"');
    expect(words(html)).toContain("1080p \u00b7 30 fps");
  });

  it("counts who watches, on the button that opens them", () => {
    expect(byRole(render(), "button", "Who is watching: Nobody is watching yet")).not.toBeNull();
    expect(words(render())).toContain("0 watching");
    const two = render({ viewers: [AIKO, KENJI] });
    expect(byRole(two, "button", "Who is watching: 2 people are watching")).not.toBeNull();
    expect(words(two)).toContain("2 watching");
    const one = render({ viewers: [KENJI] });
    expect(byRole(one, "button", "Who is watching: 1 person is watching")).not.toBeNull();
  });

  it("waits while the source or the quality is changing: Change source is held, the share goes on", () => {
    const source = (html: string) => byRole(html, "button", CHANGE_SOURCE);
    const changing = render({ changing: true });
    expect(source(changing)?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(changing, "button", STOP)?.attrs["aria-disabled"]).toBeUndefined();
    expect(source(render())?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("shows Stop busy once the share is stopping, and holds Change source", () => {
    const html = render({ phase: "stopping" });
    expect(byRole(html, "button", STOP)?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", CHANGE_SOURCE)?.attrs["aria-disabled"]).toBe("true");
    expect(html).toContain('data-state="stopping"');
  });

  it("offers no sound where the host cannot capture it", () => {
    const html = render();
    expect(html.toLowerCase()).not.toContain("sound");
    expect(html.toLowerCase()).not.toContain("audio");
    expect(byRole(html, "switch")).toBeNull();
  });

  it("turns the sound on and off where the host captures it, held while a change runs", () => {
    const on = render({ soundAvailable: true, sound: true });
    expect(byRole(on, "switch", "Include sound")).not.toBeNull();
    expect(isChecked(on, "Include sound")).toBe(true);
    expect(isChecked(render({ soundAvailable: true }), "Include sound")).toBe(false);
    const changing = render({ soundAvailable: true, changing: true });
    const held = byRole(changing, "switch", "Include sound");
    expect("disabled" in (held?.attrs ?? {})).toBe(true);
    const stopping = render({ soundAvailable: true, phase: "stopping" });
    expect("disabled" in (byRole(stopping, "switch", "Include sound")?.attrs ?? {})).toBe(true);
  });

  it("is written in Turkish when the app is", () => {
    const html = render({}, "tr");
    expect(byRole(html, "img", "Payla\u015f\u0131yorsun")).not.toBeNull();
    expect(byRole(html, "button", "Ekran payla\u015f\u0131m\u0131n\u0131 durdur")).not.toBeNull();
    expect(words(html)).toContain("Kaynağı değiştir");
  });
});
