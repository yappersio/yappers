import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NO_SCREEN_SHARE, screenShareStore } from "../screenShare/screenShareStore";
import { shareController } from "../screenShare/shareController";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { FriendCodeCard } from "./FriendCodeCard";
import { friendCodeStore } from "./friendCodeStore";

// Review R3-01 and R3-06: the friend code is for handing out on purpose, so every place that
// draws it (Home's code panel, People's nav column, the QR dialog) masks it while this device
// shares its screen -- from the local start of the share, before the backend says it is live.

vi.mock("../../bridge/shortCodesBridge", () => ({
  friendShortCode: vi.fn(() => new Promise(() => {})),
  rotateFriendShortCode: vi.fn(),
}));

const ACCOUNT = "a".repeat(64);
const CODE = "4XH2K-9MQ7R";

function draw(compact: boolean, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <FriendCodeCard accountId={ACCOUNT} compact={compact} />
    </I18nProvider>,
  );
}

function goLive() {
  screenShareStore.getState().applyEvent({
    ...NO_SCREEN_SHARE,
    live: {
      generation: "1",
      quality: { resolution: "p720", frameRate: 30 },
      stream: { codec: "vp8", width: 1280, height: 720, fps: 30, audio: false, source: "screen" },
      viewers: [],
    },
  });
}

beforeEach(() => {
  friendCodeStore.setState({ entry: { accountId: ACCOUNT, phase: "ready", code: CODE } });
  screenShareStore.getState().reset();
  // SSR reads each store's construction snapshot; these specimens supply the current fixture.
  vi.spyOn(friendCodeStore, "getInitialState").mockImplementation(friendCodeStore.getState);
  vi.spyOn(screenShareStore, "getInitialState").mockImplementation(screenShareStore.getState);
});

afterEach(() => {
  vi.restoreAllMocks();
  friendCodeStore.setState({ entry: null });
  screenShareStore.getState().reset();
});

describe("Your friend code while this device shares its screen", () => {
  it("shows the code with Copy and Show QR while nothing is shared", () => {
    const html = draw(false);
    expect(html).toContain(CODE);
    expect(byRole(html, "button", "Show QR")).not.toBeNull();
  });

  for (const compact of [false, true]) {
    it(`masks the code and offers no Copy, QR or Change while live (${compact ? "People" : "Home"})`, () => {
      goLive();
      const html = draw(compact);
      expect(html).not.toContain(CODE);
      expect(html).toContain('<span class="hub-visually-hidden">Friend code hidden while sharing</span>');
      expect(byRole(html, "button", "Show QR")).toBeNull();
      expect(byRole(html, "button", "Change code")).toBeNull();
      expect(html).not.toMatch(/Copy/u);
    });
  }

  it("masks from the local start of a share, before the backend's live arrives", () => {
    vi.spyOn(shareController, "getState").mockReturnValue({
      ...shareController.getState(),
      phase: "starting",
    });
    const html = draw(false);
    expect(html).not.toContain(CODE);
    expect(html).toContain('<span class="hub-visually-hidden">Friend code hidden while sharing</span>');
  });

  it("masks in Turkish too", () => {
    goLive();
    const html = draw(true, "tr");
    expect(html).not.toContain(CODE);
    expect(html).toContain('<span class="hub-visually-hidden">Ekran paylaşırken arkadaş kodu gizli</span>');
  });
});
