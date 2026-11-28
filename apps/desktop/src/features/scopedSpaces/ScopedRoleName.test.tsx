import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { LookId } from "../../shared/theme/experiences";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";
import { byRole, parseMarkup } from "../../test/markup";

import {
  ScopedMemberLooksProvider,
  ScopedRoleBadge,
  ScopedRoleLabel,
  roleNameStyle,
  useNameLook,
} from "./ScopedRoleName";
import { readableRoleColor } from "./roleColor";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

// A static render reads a store's initial state, so the look on screen and the Space's cached
// lists are stubbed: each test picks the look its colours are made readable in and the entries the
// provider finds.
const stub = vi.hoisted(() => ({
  look: "sky-light" as LookId,
  entries: {} as Record<string, unknown>,
}));

vi.mock("../../shared/theme/applyAppearance", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../shared/theme/applyAppearance")>();
  const real = actual.appliedAppearanceStore;
  const states = new Map<LookId, ReturnType<typeof real.getState>>();
  const current = () => {
    let state = states.get(stub.look);
    if (state === undefined) {
      const base = real.getState();
      state = { ...base, effective: { ...base.effective, look: stub.look } };
      states.set(stub.look, state);
    }
    return state;
  };
  return { ...actual, appliedAppearanceStore: { ...real, getState: current, getInitialState: current } };
});

vi.mock("./scopedSpaceQueryStore", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./scopedSpaceQueryStore")>();
  return {
    ...actual,
    useScopedSpaceQuery: (_accountId: string, key: string) => (stub.entries[key] ?? null) as ScopedQueryEntry | null,
  };
});

afterEach(() => {
  stub.look = "sky-light";
  stub.entries = {};
});

const SPACE_ID = "a".repeat(64);
const ACCOUNT_ID = "9".repeat(64);
const KENJI = "1".repeat(64);
const MERT = "2".repeat(64);
const MODS = "b".repeat(64);
const CREW = "c".repeat(64);

function html(node: React.ReactNode): string {
  return renderToStaticMarkup(node);
}

describe("ScopedRoleBadge before the icon library has loaded", () => {
  it("holds the icon's place as an empty box, named by its role", () => {
    const markup = html(<ScopedRoleBadge badge="crown" roleName="Keepers" size={16} />);
    expect(byRole(markup, "img", "Keepers")).not.toBeNull();
    expect(markup).toContain('data-state="empty"');
    expect(markup).toContain('width="16"');
  });
});

describe("ScopedRoleBadge", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  it("draws the role's icon in the name's colour, named by the role it belongs to", () => {
    const markup = html(<ScopedRoleBadge badge="crown" roleName="Keepers" color="#3498db" />);
    const badge = byRole(markup, "img", "Keepers");
    expect(badge?.attrs["data-scope"]).toBe("role-badge");
    expect(badge?.attrs.style).toBe("color:#3498db");
    expect(markup).toContain('data-icon="crown"');
    expect(markup).toContain('width="14"');
    // A tooltip names the role, never a native title.
    expect(markup).not.toContain("title=");
  });

  it("takes the surrounding text colour when the name has none", () => {
    const badge = byRole(html(<ScopedRoleBadge badge="crown" roleName="Keepers" />), "img", "Keepers");
    expect(badge?.attrs.style).toBeUndefined();
  });

  it("draws nothing for an icon the library no longer has", () => {
    for (const badge of ["retired-icon", "__proto__", "constructor"]) {
      expect(html(<ScopedRoleBadge badge={badge} roleName="Keepers" />), badge).toBe("");
    }
  });

  it("is decorative beside its own role's name: not read out, no tooltip to repeat it", () => {
    const markup = html(<ScopedRoleBadge badge="crown" roleName="Keepers" decorative />);
    const root = parseMarkup(markup).children[0];
    expect(root.attrs["aria-hidden"]).toBe("true");
    expect(root.attrs.role).toBeUndefined();
    expect(root.attrs["aria-label"]).toBeUndefined();
  });
});

describe("ScopedRoleLabel", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  const role = (look: Partial<ScopedRoleSummary>): ScopedRoleSummary => ({
    roleId: MODS,
    name: "Moderators",
    permissions: [],
    color: null,
    badge: null,
    hoist: false,
    memberCount: 1,
    ...look,
  });

  it("is the role's name, in its colour as it reads in the look, after its badge", () => {
    stub.look = "sky-light";
    const markup = html(<ScopedRoleLabel role={role({ color: 0xf1c40f, badge: "crown" })} />);
    const name = markup.slice(markup.indexOf('data-part="name"'));
    expect(name).toContain(`style="color:${readableRoleColor(0xf1c40f, "sky-light")}"`);
    expect(name).toContain(">Moderators<");
    expect(markup.indexOf("role-badge")).toBeLessThan(markup.indexOf('data-part="name"'));
    // The badge sits right beside the name: it is not read a second time.
    expect(markup).toContain('aria-hidden="true"');
    expect(byRole(markup, "img", "Moderators")).toBeNull();
  });

  it("is only the name for a role with neither", () => {
    const markup = html(<ScopedRoleLabel role={role({})} />);
    expect(markup).not.toContain("role-badge");
    expect(markup).not.toContain("style=");
    expect(markup).toContain(">Moderators<");
  });

  it("marks a role's name so no look recases it", () => {
    expect(html(<ScopedRoleLabel role={role({ name: "Şefler" })} />)).toContain('data-user-text=""');
    expect(html(<ScopedRoleLabel role={role({ name: "Chiefs" })} />)).not.toContain("lang=");
  });
});

describe("roleNameStyle", () => {
  it("styles a name only when it has a colour", () => {
    expect(roleNameStyle("#3498db")).toEqual({ color: "#3498db" });
    expect(roleNameStyle(undefined)).toBeUndefined();
  });
});

describe("the looks a Space scene hands its rows", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  function member(accountId: string, roleIds: string[]): ScopedSpaceMember {
    return {
      accountId,
      isOwner: false,
      isLocal: false,
      displayName: null,
      membershipOperationId: "e".repeat(64),
      isAdmin: false,
      roleIds,
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    };
  }

  function loaded(roles: ScopedRoleSummary[], members: ScopedSpaceMember[]) {
    stub.entries = {
      [`members:${SPACE_ID}`]: { kind: "members", spaceId: SPACE_ID, status: "ready", members },
      [`roles:${SPACE_ID}`]: { kind: "roles", spaceId: SPACE_ID, status: "ready", roles, offers: [] },
    };
  }

  const roles: ScopedRoleSummary[] = [
    { roleId: MODS, name: "Moderators", permissions: [], color: 0x3498db, badge: "crown", hoist: true, memberCount: 1 },
    { roleId: CREW, name: "Crew", permissions: [], color: null, badge: null, hoist: false, memberCount: 1 },
  ];

  function Probe({ accountId }: { accountId: string }) {
    const look = useNameLook(accountId);
    return (
      <p data-probe="" style={look.style}>
        {look.badge}
      </p>
    );
  }

  function probe(accountId: string): string {
    return html(
      <ScopedMemberLooksProvider accountId={ACCOUNT_ID} spaceId={SPACE_ID}>
        <Probe accountId={accountId} />
      </ScopedMemberLooksProvider>,
    );
  }

  it("draws a member's name in its top role's colour with the badge that role names", () => {
    loaded(roles, [member(KENJI, [MODS, CREW]), member(MERT, [CREW])]);
    stub.look = "relay-dark";
    const markup = probe(KENJI);
    expect(markup).toContain(`style="color:${readableRoleColor(0x3498db, "relay-dark")}"`);
    expect(byRole(markup, "img", "Moderators")).not.toBeNull();
  });

  it("makes the colour readable in the look on screen", () => {
    loaded(roles, [member(KENJI, [MODS])]);
    stub.look = "sky-light";
    const light = probe(KENJI);
    stub.look = "relay-dark";
    const dark = probe(KENJI);
    expect(light).not.toBe(dark);
    expect(light).toContain(readableRoleColor(0x3498db, "sky-light"));
  });

  it("leaves a member with no colour or badge, and anyone the Space does not list, as they were", () => {
    loaded(roles, [member(KENJI, [MODS]), member(MERT, [CREW])]);
    expect(probe(MERT)).toBe('<p data-probe=""></p>');
    expect(probe("f".repeat(64))).toBe('<p data-probe=""></p>');
  });

  it("names nobody until both the members and the roles are loaded", () => {
    loaded(roles, [member(KENJI, [MODS])]);
    delete stub.entries[`roles:${SPACE_ID}`];
    expect(probe(KENJI)).toBe('<p data-probe=""></p>');
    loaded(roles, [member(KENJI, [MODS])]);
    delete stub.entries[`members:${SPACE_ID}`];
    expect(probe(KENJI)).toBe('<p data-probe=""></p>');
  });

  it("changes a name's look with its roles: the role a member lost no longer colours it", () => {
    loaded(roles, [member(KENJI, [MODS])]);
    expect(probe(KENJI)).toContain("style=");
    loaded(roles, [member(KENJI, [])]);
    expect(probe(KENJI)).toBe('<p data-probe=""></p>');
    loaded(roles.filter((entry) => entry.roleId !== MODS), [member(KENJI, [MODS])]);
    expect(probe(KENJI)).toBe('<p data-probe=""></p>');
  });

  it("is plain outside a Space scene", () => {
    expect(html(<Probe accountId={KENJI} />)).toBe('<p data-probe=""></p>');
  });
});
