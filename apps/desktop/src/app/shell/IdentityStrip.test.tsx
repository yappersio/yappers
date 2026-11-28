import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { currentFriendCodes } from "../../features/people/currentFriendCodeStore";
import { accountsStore } from "../../features/accounts/accountsStore";
import { NO_SCREEN_SHARE, screenShareStore } from "../../features/screenShare/screenShareStore";
import { screenPublisher } from "../../features/screenShare/publishers";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, type MarkupNode } from "../../test/markup";
import { IdentityFriendCodeControl, IdentityStrip } from "./IdentityStrip";

const ACCOUNT = "a".repeat(64);
const CODE = "4XH2K-9MQ7R";

/** The strip's element of `part`. */
function parseMarkupPart(html: string, part: string): MarkupNode | null {
  const visit = (node: MarkupNode): MarkupNode | null =>
    node.attrs["data-scope"] === "identity-strip" && node.attrs["data-part"] === part
      ? node
      : node.children.reduce<MarkupNode | null>((found, child) => found ?? visit(child), null);
  return visit(parseMarkup(html));
}

function draw(node: React.ReactElement, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <MemoryRouter>{node}</MemoryRouter>
  </I18nProvider>);
}
const strip = () => <IdentityStrip accountId={ACCOUNT} online
  profile={{ displayName: "Deniz", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 }} />;

beforeEach(() => {
  currentFriendCodes.store.setState({ entry: { accountId: ACCOUNT, phase: "ready", code: CODE } });
  accountsStore.setState({ entries: null, loading: false, error: null });
  screenShareStore.getState().reset();
  // SSR normally reads each store's construction snapshot; this specimen supplies its current fixture.
  vi.spyOn(currentFriendCodes.store, "getInitialState").mockImplementation(currentFriendCodes.store.getState);
  vi.spyOn(screenShareStore, "getInitialState").mockImplementation(screenShareStore.getState);
});
afterEach(() => {
  vi.restoreAllMocks();
  currentFriendCodes.store.setState({ entry: null });
  screenShareStore.getState().reset();
});

describe("the identity strip friend code", () => {
  it("shows a copyable friend code as a sibling of the profile action, with no node id", () => {
    const html = draw(strip());
    expect(byRole(html, "button", `Copy friend code ${CODE}`)).not.toBeNull();
    expect(html).toContain(CODE);
    expect(html).not.toContain("Node");
    const findNestedButton = (node: MarkupNode, inButton = false): boolean =>
      (node.tag === "button" && inButton) || node.children.some((child) => findNestedButton(child, inButton || node.tag === "button"));
    expect(findNestedButton(parseMarkup(html))).toBe(false);
    expect(byRole(html, "button", "Switch account")).not.toBeNull();
  });

  it("offers explicit Get when the local account has no code", () => {
    currentFriendCodes.store.setState({ entry: { accountId: ACCOUNT, phase: "ready", code: null } });
    const html = draw(strip());
    const button = byRole(html, "button", "Get a friend code");
    expect(button?.attrs["data-state"]).toBe("absent");
    expect(button?.attrs.disabled).toBeUndefined();
  });

  it("masks every trace of the code while this device is live", () => {
    screenShareStore.getState().applyEvent({ ...NO_SCREEN_SHARE, live: [{
      track: "screen", generation: "1", quality: { resolution: "p720", frameRate: 30, bestFor: "motion" },
      stream: { codec: "vp8", width: 1280, height: 720, fps: 30, audio: false, low: false }, viewers: [],
    }] });
    const html = draw(strip());
    expect(html).not.toContain(CODE);
    // No caption says why: the line is simply empty, with a hint for screen readers only.
    expect(byRole(html, "button", "Friend code hidden while sharing")).toBeNull();
    expect(html).toContain('<span class="hub-visually-hidden">Friend code hidden while sharing</span>');
    const hidden = parseMarkupPart(html, "friend-code");
    expect(hidden?.tag).toBe("span");
    expect(hidden?.attrs["data-state"]).toBe("masked");
    expect(hidden?.attrs.title).toBeUndefined();
  });

  it("masks from the local start of a share, before the backend's live arrives (R3-06)", () => {
    for (const phase of ["picking", "starting", "live", "stopping"] as const) {
      vi.spyOn(screenPublisher, "getState").mockReturnValue({ ...screenPublisher.getState(), phase });
      const html = draw(strip());
      expect(html, phase).not.toContain(CODE);
      expect(html, phase).toContain('<span class="hub-visually-hidden">Friend code hidden while sharing</span>');
      vi.mocked(screenPublisher.getState).mockRestore();
    }
  });

  it("keeps the code visible when another device of the same account is sharing", () => {
    screenShareStore.getState().applyEvent({ ...NO_SCREEN_SHARE, streams: [{
      sharer: { accountId: ACCOUNT, deviceId: "b".repeat(64) }, track: "screen",
      info: { generation: "1", sound: false, encodings: [{ id: 0, codec: "vp8",
        width: 1280, height: 720, fps: 30, bitrateKbps: 2500, temporalLayers: 0 }] },
    }] });
    const html = draw(strip());
    expect(html).toContain(CODE);
    expect(byRole(html, "button", `Copy friend code ${CODE}`)?.attrs.disabled).toBeUndefined();
  });

  it("keeps the ready code visible during copy and offers a stable read Retry after failure", () => {
    const copying = draw(<IdentityFriendCodeControl entry={{ accountId: ACCOUNT, phase: "ready", code: CODE }}
      masked={false} copying onAction={() => {}} />);
    expect(copying).toContain(CODE);
    expect(byRole(copying, "button", "Copying friend code\u2026")?.attrs["aria-busy"]).toBe("true");
    const failed = draw(<IdentityFriendCodeControl entry={{ accountId: ACCOUNT, phase: "failed",
      action: "peek", errorCode: "short_code_failed" }} masked={false} onAction={() => {}} />);
    expect(byRole(failed, "button", "Retry friend code")).not.toBeNull();
    expect(failed).not.toContain(CODE);
  });

  it("speaks Turkish and masks the code without translating or exposing its secret value", () => {
    expect(byRole(draw(strip(), "tr"), "button", `Arkadaş kodunu kopyala: ${CODE}`))
      .not.toBeNull();
    const html = draw(<IdentityFriendCodeControl entry={{ accountId: ACCOUNT, phase: "ready", code: CODE }}
      masked onAction={() => {}} />, "tr");
    expect(html).not.toContain(CODE);
    expect(html).toContain('<span class="hub-visually-hidden">Ekran paylaşırken arkadaş kodu gizli</span>');
  });
});
