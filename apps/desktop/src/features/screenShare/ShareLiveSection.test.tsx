import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked, parseMarkup, textContent } from "../../test/markup";

import { ShareLiveView } from "./ShareLiveSection";

type LiveShare = Parameters<typeof ShareLiveView>[0]["share"];

const LIVE: LiveShare = {
  phase: "live",
  surface: "monitor",
  quality: { resolution: "p1080", frameRate: 30 },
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
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ShareLiveView
        share={{ ...LIVE, ...share }}
        nameOf={(accountId) => NAMES[accountId] ?? accountId}
        previewLabel="Preview of what you share"
        showPreview={showPreview}
        onStop={() => {}}
        onChangeSource={() => {}}
        onQuality={() => {}}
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
  it("says the reader is live, with what is shared and at which quality", () => {
    const html = render();
    expect(byRole(html, "img", "You're live")).not.toBeNull();
    expect(hasPart(html, "live-badge", "dot")).toBe(true);
    expect(byRole(html, "status")?.attrs["data-part"]).toBe("title");
    expect(words(html)).toContain("Screen");
    expect(words(html)).toContain("1080p \u00b7 30 fps");
    expect(words(render({ surface: "window" }))).toContain("Window");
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
    expect(byRole(html, "img", "Yay\u0131ndas\u0131n")).not.toBeNull();
    expect(byRole(html, "button", "Ekran payla\u015f\u0131m\u0131n\u0131 durdur")).not.toBeNull();
    expect(words(html)).toContain("Ekran");
  });
});
