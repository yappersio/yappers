import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { HubMenu, HubMenuItem } from "../../shared/ui/primitive/HubMenu";
import { byRole, countRole } from "../../test/markup";
import { MessageComposer } from "../messages/MessageComposer";
import { ScopedComposer } from "../scopedSpaces/ScopedComposer";
import { webxdcStore, type WebxdcState } from "../webxdc/webxdcStore";

const accountId = "a".repeat(64);
const peerAccountId = "b".repeat(64);
const spaceId = "c".repeat(64);
const channelId = "d".repeat(64);

// Static renders normally see only the initial store snapshot. Capture the same
// menu model the desktop menu and the mobile sheet receive from the composer.
vi.mock("../webxdc/webxdcStore", async (original) => {
  const store = await original<typeof import("../webxdc/webxdcStore")>();
  return { ...store, useWebxdcStore: (select: (state: WebxdcState) => unknown) => select(store.webxdcStore.getState()) };
});
let items: HubMenuItem[] = [];
vi.mock("../../shared/ui/primitive/HubMenu", async (original) => {
  const menu = await original<typeof import("../../shared/ui/primitive/HubMenu")>();
  return { ...menu, HubMenu: (props: Parameters<typeof HubMenu>[0]) => {
    if (props.label === "Add to message") {
      items = props.items.filter((item): item is HubMenuItem => item.kind === undefined || item.kind === "item");
    }
    return <menu.HubMenu {...props} />;
  } };
});

afterEach(() => {
  vi.unstubAllGlobals();
  webxdcStore.setState(webxdcStore.getInitialState(), true);
  items = [];
});

function render(chat: "dm" | "channel", width: number, userAgent = "Desktop", {
  available = true, canAttach = true, thread,
}: { available?: boolean; canAttach?: boolean; thread?: string } = {}) {
  vi.stubGlobal("navigator", { userAgent });
  vi.stubGlobal("window", { matchMedia: (query: string) => ({ matches: query === "(max-width: 640px)" && width <= 640 }) });
  webxdcStore.setState({ available, accountId });
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      {chat === "dm"
        ? <MessageComposer accountId={accountId} peerAccountId={peerAccountId} peerName="Aiko" />
        : <ScopedComposer accountId={accountId} spaceId={spaceId} channelId={channelId} channelName="news"
            readOnly={false} canAttach={canAttach} canPoll={false} thread={thread} members={null} contacts={[]} localName={null}
            editing={null} onEditLast={() => {}} onEditEnd={() => {}} />}
    </I18nProvider>,
  );
}

it("keeps the plus hidden without attachment permission", () => {
  const html = render("channel", 360, "Android", { canAttach: false });
  expect(byRole(html, "button", "Add to message")).toBeNull();
  expect(items).toEqual([]);
  expect(countRole(html, "button")).toBe(2);
});

it("keeps file actions but omits Yapps in a thread", () => {
  render("channel", 360, "Android", { thread: "e".repeat(64) });
  expect(items.map((item) => item.label)).toEqual(["Photos", "Files", "Camera"]);
});

describe.each(["dm", "channel"] as const)("compact %s composer", (chat) => {
  it.each([["Android", 800], ["iPhone", 844], ["Desktop", 640]] as const)(
    "keeps only add, text, emoji and send on %s at %i px",
    (platform, width) => {
      const html = render(chat, width, platform);
      expect(byRole(html, "button", "Add to message")?.attrs["aria-haspopup"]).toBe("menu");
      expect(byRole(html, "textbox", chat === "dm" ? "Message to Aiko" : "Message #news")?.tag).toBe("textarea");
      expect(html).toContain('data-compact=""');
      expect(byRole(html, "button", "Emoji, GIFs and stickers")).not.toBeNull();
      expect(byRole(html, "button", "Send")).not.toBeNull();
      expect(countRole(html, "button")).toBe(3);
      expect(items.map((item) => item.label)).toEqual([
        ...(platform === "Desktop" ? ["Attach files"] : ["Photos", "Files", "Camera"]),
        ...(chat === "dm" ? ["Create poll"] : []),
        "My Yapps", "Yapp catalog", "Recent Yapps",
      ]);
      expect(items.every((item) => item.icon && !item.disabled)).toBe(true);
      const target = chat === "dm" ? { kind: "dm", peerAccountId, name: "Aiko" }
        : { kind: "channel", roomId: spaceId, channelId, name: "news" };
      items.find((item) => item.label === "My Yapps")!.onSelect();
      expect(webxdcStore.getState()).toMatchObject({ addTo: target, addSource: "mine" });
      items.find((item) => item.label === "Yapp catalog")!.onSelect();
      expect(webxdcStore.getState()).toMatchObject({ addTo: target, addSource: "catalog" });
    },
  );

  it("keeps both shortcuts outside the menu on wide desktop", () => {
    const html = render(chat, 641);
    expect(html).not.toContain('data-compact=""');
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "button", "Yapps")).not.toBeNull();
    expect(byRole(html, "button", "Your Yapp sessions")).not.toBeNull();
    expect(items).toEqual([]);
  });

  it("omits Yapp actions when the platform cannot run them", () => {
    render(chat, 375, "Android", { available: false });
    expect(items.map((item) => item.label)).toEqual(["Photos", "Files", "Camera", ...(chat === "dm" ? ["Create poll"] : [])]);
  });
});
