import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  AppSnapshot,
  ContactSnapshot,
  DeviceListSnapshot,
  ProfileSnapshot,
} from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { registerDefaultDecor } from "../../shared/theme/decorSlots";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { HomeRoute } from "./HomeRoute";

// A trivial pass-through Home hero: it is P2A's and every pack's own slot to
// draw (design-system 2.7); this test covers HomeRoute's own content and
// wiring, not a decor implementation.
registerDefaultDecor("HomeHero", function TestHomeHero({ profile, children }) {
  return (
    <section data-scope="home-hero" data-part="root">
      {profile !== null && (
        <span data-scope="home-hero" data-part="name">
          {profile.displayName}
        </span>
      )}
      {children}
    </section>
  );
});
registerDefaultDecor("ContextCard", function TestContextCard() {
  return null;
});
registerDefaultDecor("LinkMap", function TestLinkMap() {
  return null;
});

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  getRecentActivity: vi.fn().mockReturnValue(new Promise(() => {})),
}));

const ACCOUNT_ID = "a".repeat(64);

function backend(overrides: Partial<AppSnapshot["backend"]> = {}): AppSnapshot["backend"] {
  return {
    storeOpen: true,
    schemaVersion: 1,
    supportedSchemaVersion: 1,
    contentStorageDegraded: false,
    network: { state: "ready" },
    mailbox: { state: "ready" },
    ...overrides,
  } as AppSnapshot["backend"];
}

function devices(items: DeviceListSnapshot["items"] = []): DeviceListSnapshot {
  return { manifestId: "manifest-a", items };
}

function contact(accountId: string, state: ContactSnapshot["state"], displayName: string): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: state === "pending" ? "req-1" : null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 },
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
  };
}

function render(
  profile: ProfileSnapshot | null,
  contacts: ContactSnapshot[],
  deviceList: DeviceListSnapshot,
  backendState: AppSnapshot["backend"],
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={["/home"]}>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <HomeRoute
          accountId={ACCOUNT_ID}
          profile={profile}
          contacts={contacts}
          devices={deviceList}
          backend={backendState}
          refreshState={{ kind: "idle" }}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

/** The first descendant (depth-first) with this `data-scope`/`data-part` pair. */
function partOf(html: string, scope: string, part: string): MarkupNode | null {
  return findPart(parseMarkup(html), scope, part);
}

function findPart(node: MarkupNode, scope: string, part: string): MarkupNode | null {
  if (node.attrs["data-scope"] === scope && node.attrs["data-part"] === part) return node;
  for (const child of node.children) {
    const found = findPart(child, scope, part);
    if (found !== null) return found;
  }
  return null;
}

beforeEach(() => {
  canonicalStore.setState({
    loadState: {
      kind: "ready",
      snapshot: {
        revision: 1,
        backend: backend(),
        account: {
          state: "ready",
          accountId: ACCOUNT_ID,
          deviceId: "d".repeat(64),
          deviceGeneration: 1,
          profile: null,
          friendInvite: null,
          contacts: [],
          devices: devices(),
          isAdmin: false,
          backupPending: false,
        },
      } satisfies AppSnapshot,
    },
    revision: 1,
    refreshState: { kind: "idle" },
  });
});

describe("HomeRoute hero", () => {
  it("prompts to set up a profile before one exists", () => {
    const html = render(null, [], devices(), backend());
    expect(html).toContain("Set up your profile");
    expect(byRole(html, "button", "Edit profile")).not.toBeNull();
  });

  it("greets the account by its display name once a profile exists", () => {
    const profile: ProfileSnapshot = {
      displayName: "Deniz",
      about: null,
      status: "Heads down",
      hasAvatar: false, photoHash: null, banner: null, automated: false,
      revision: 1,
    };
    const html = render(profile, [], devices(), backend());
    const greeting = partOf(html, "home-hero", "greeting");
    expect(greeting).not.toBeNull();
    expect(textContent(greeting as MarkupNode)).toContain("Deniz");
    const status = partOf(html, "home-hero", "status");
    expect(status).not.toBeNull();
    expect(textContent(status as MarkupNode)).toBe("Heads down");
  });
});

describe("HomeRoute attention", () => {
  it("draws no attention panel when nothing needs you (test 0.0.1 #37)", () => {
    const html = render(null, [], devices(), backend());
    expect(html).not.toContain('data-panel="attention"');
  });

  it("lists a pending request as a row with Accept and Ignore (test 0.0.1 #102)", () => {
    const html = render(null, [contact("b".repeat(64), "pending", "Kenji")], devices(), backend());
    expect(html).toContain("Friend requests");
    expect(byRole(html, "button", "Accept Kenji")).not.toBeNull();
    expect(byRole(html, "button", "Ignore")).not.toBeNull();
  });

  it("links the rest of more than three requests to People's Pending", () => {
    const pending = ["b", "c", "d", "e"].map((letter) => contact(letter.repeat(64), "pending", letter));
    const html = render(null, pending, devices(), backend());
    expect(byRole(html, "link", "All (4)")?.attrs.href).toBe("/people/pending");
  });

  it("surfaces degraded content storage with a Settings link", () => {
    const html = render(null, [], devices(), backend({ contentStorageDegraded: true }));
    expect(html).toContain("Storage needs attention.");
    expect(byRole(html, "link", "Settings")?.attrs.href).toBe("/settings/contribution");
  });

  it("never renders a refreshing attention item even though refreshState is refreshing", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter initialEntries={["/home"]}>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <HomeRoute
            accountId={ACCOUNT_ID}
            profile={null}
            contacts={[]}
            devices={devices()}
            backend={backend()}
            refreshState={{ kind: "refreshing" }}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
    // deriveHomeAttention (frozen) still emits a "refreshing" item; the status
    // pill owns that state (design-system 10.10), so HomeAttention filters it.
    expect(html).not.toContain("Refreshing canonical state");
    expect(html).not.toContain('data-panel="attention"');
  });
});

describe("HomeRoute nav", () => {
  it("lists accepted people and skips pending ones", () => {
    const html = render(
      null,
      [contact("b".repeat(64), "accepted", "Mira"), contact("c".repeat(64), "pending", "Yuki")],
      devices(),
      backend(),
    );
    const nav = html.slice(0, html.indexOf('data-scope="home" data-part="root"'));
    expect(partOf(html, "home-nav", "section-title")).not.toBeNull();
    expect(nav).toContain("Mira");
    expect(nav).not.toContain("Yuki");
  });

  it("shows the empty note when there are no accepted people", () => {
    const html = render(null, [], devices(), backend());
    expect(html).toContain("No people yet.");
  });
});

describe("HomeRoute devices", () => {
  it.each(["en", "tr"] as const)("keeps the %s Pair device action without a repeated pairing hint", (locale) => {
    const html = render(null, [], devices(), backend(), locale);
    expect(partOf(html, "home-devices", "pair")).not.toBeNull();
    expect(partOf(html, "home-devices", "pair-hint")).toBeNull();
    expect(byRole(html, "link", locale === "en" ? "Pair device" : "Cihaz eşleştir")?.attrs.href).toBe("/devices");
  });
  it("lists other devices and folds the rest into +N more", () => {
    const items: DeviceListSnapshot["items"] = Array.from({ length: 8 }, (_, index) => ({
      deviceId: `dev-${index}`.padEnd(20, "0"),
      deviceGeneration: 1,
      status: "active" as const,
      isLocal: index === 0,
      irohEndpointId: index === 1 ? null : "endpoint",
      name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
    }));
    const html = render(null, [], devices(items), backend());
    expect(partOf(html, "home-devices", "device")).not.toBeNull();
    // 7 non-local devices; deviceOrbitProjection reserves one slot for the
    // "+N" node, so 5 show and "+2 more" (matching the LinkMap's own count)
    // links to Devices.
    expect(byRole(html, "link", "+2 more")?.attrs.href).toBe("/devices");
  });
});
