import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { EXPERIENCE_IDS, lookFor, type ExperienceId } from "../../shared/theme/experiences";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";

import { ScopedMemberPanel } from "./ScopedMemberPanel";
import { readableRoleColor } from "./roleColor";
import type {
  ScopedSpaceMembersEntry,
  ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";

// A static render reads a store's initial state, so the applied experience and the Space's
// presence are stubbed: each test picks the look it renders in (Open Sky by default).
const stub = vi.hoisted(() => ({
  experience: "sky" as ExperienceId,
  presence: null as ScopedSpacePresence | null,
}));

vi.mock("../../shared/theme/applyAppearance", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../shared/theme/applyAppearance")>();
  const { lookFor: lookOf } = await import("../../shared/theme/experiences");
  const real = actual.appliedAppearanceStore;
  const states = new Map<ExperienceId, ReturnType<typeof real.getState>>();
  const current = () => {
    let state = states.get(stub.experience);
    if (state === undefined) {
      const base = real.getState();
      state = {
        ...base,
        effective: {
          ...base.effective,
          experience: stub.experience,
          look: lookOf(stub.experience, "dark"),
        },
      };
      states.set(stub.experience, state);
    }
    return state;
  };
  return { ...actual, appliedAppearanceStore: { ...real, getState: current, getInitialState: current } };
});

vi.mock("../../app/shell/spacePresence", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../app/shell/spacePresence")>();
  return { ...actual, useSpacePresence: () => stub.presence };
});

afterEach(() => {
  stub.experience = "sky";
  stub.presence = null;
});

beforeAll(async () => {
  await loadGameIcons();
});

const SPACE_ID = "a".repeat(64);
const OWNER = "b".repeat(64);
const LOCAL = "c".repeat(64);
const KENJI = "1".repeat(64);
const ELIF = "2".repeat(64);
const MERT = "3".repeat(64);
const SOFIA = "4".repeat(64);
const MODS = "8".repeat(64);
const CREW = "9".repeat(64);
const WATCH = "7".repeat(64);

const prefix = (accountId: string) => accountId.slice(0, 12);

function member(accountId: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: accountId.slice(0, 2).padEnd(64, "0"),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...overrides,
  };
}

const membersEntry: ScopedSpaceMembersEntry = {
  kind: "members",
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  spaceId: SPACE_ID,
  members: [
    member(OWNER, { isOwner: true }),
    member(LOCAL, { isLocal: true }),
    member(KENJI, { roleIds: [MODS] }),
    member(ELIF, { roleIds: [CREW] }),
    member(MERT),
    member(SOFIA, { roleIds: [MODS] }),
  ],
};

function role(roleId: string, name: string, look: Partial<ScopedRoleSummary>): ScopedRoleSummary {
  return { roleId, name, permissions: [], color: null, badge: null, hoist: false, memberCount: 1, ...look };
}

function rolesEntry(roles: ScopedRoleSummary[]): ScopedSpaceRolesEntry {
  return { kind: "roles", status: "ready", requestGeneration: 1, errorCode: null, spaceId: SPACE_ID, roles, offers: [] };
}

const MODERATORS = role(MODS, "Moderators", { color: 0x3498db, badge: "crossed-swords", hoist: true });
const CREW_ROLE = role(CREW, "Crew", { hoist: true });

/** Everyone online but Sofia, who was last seen a while ago. */
const PRESENCE: ScopedSpacePresence = {
  sharing: true,
  members: [OWNER, LOCAL, KENJI, ELIF, MERT].map((accountId) => ({
    accountId,
    online: true,
    lastSeenMs: null,
    link: null,
  })),
};

function render(
  roles: ScopedSpaceRolesEntry | null,
  experience: ExperienceId = "sky",
  members: ScopedSpaceMembersEntry = membersEntry,
) {
  stub.experience = experience;
  stub.presence = PRESENCE;
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberPanel
          spaceId={SPACE_ID}
          isOwner={false}
          isAdmin={false}
          permissions={["send_message", "view_channel"]}
          entry={members}
          moderationEntry={null}
          rolesEntry={roles}
          contacts={[]}
          onSnapshot={() => {}}
          onClose={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

/** The markup of the row of `accountId`, up to the next row. */
function rowOf(html: string, accountId: string): string {
  const start = html.indexOf(`data-account-id="${accountId}"`);
  if (start < 0) throw new Error(`no row for ${accountId}`);
  const next = html.indexOf('data-part="row"', start);
  return html.slice(start, next < 0 ? html.length : next);
}

/** The heading texts, in order, with the section each is for. */
function headings(html: string): string[] {
  return [...html.matchAll(/data-part="head-glyph" data-section="([a-z]+)"[\s\S]*?data-part="head-text"[^>]*>([^<]*)</gu)].map(
    (match) => `${match[1]}:${match[2]}`,
  );
}

describe("a hoisted role in the member panel", () => {
  const roles = rolesEntry([MODERATORS, CREW_ROLE]);

  it("heads each role's group with the role's own name, above Online and Offline, in Lens", () => {
    const html = render(roles, "lens");
    expect(headings(html)).toEqual([
      "role:Moderators",
      "role:Crew",
      "online:Here now",
      "offline:Away",
    ]);
    // Each holder sits under its role's heading.
    expect(html.indexOf(`data-account-id="${KENJI}"`)).toBeGreaterThan(html.indexOf(">Moderators<"));
    expect(html.indexOf(`data-account-id="${KENJI}"`)).toBeLessThan(html.indexOf(">Crew<"));
    expect(html.indexOf(`data-account-id="${ELIF}"`)).toBeGreaterThan(html.indexOf(">Crew<"));
    expect(html.indexOf(`data-account-id="${ELIF}"`)).toBeLessThan(html.indexOf(">Here now<"));
    // Sofia holds Moderators but is offline: she stays among the offline.
    expect(html.indexOf(`data-account-id="${SOFIA}"`)).toBeGreaterThan(html.indexOf(">Away<"));
  });

  it("counts each group's rows in its heading", () => {
    const html = render(roles, "lens");
    const counts = [...html.matchAll(/<span(?=[^>]*data-part="head-count")(?=[^>]*data-numeric="")[^>]*>(\d+)<\/span>/gu)].map((match) => match[1]);
    expect(counts).toEqual(["1", "1", "3", "1"]);
  });

  it("keeps Open Sky's Here now card, headed by role groups only while some role has an online holder", () => {
    // Sky lists who is here under the card's title; a hoisted role's group keeps its heading.
    const sky = render(roles, "sky");
    expect(headings(sky)).toEqual(["role:Moderators", "role:Crew", "online:Online"]);
    expect(sky).not.toContain(`data-account-id="${SOFIA}"`);
    // Without a hoisted role the card lists its one group with no heading, as before.
    const plain = render(rolesEntry([{ ...MODERATORS, hoist: false }, { ...CREW_ROLE, hoist: false }]), "sky");
    expect(headings(plain)).toEqual([]);
    expect(plain).not.toContain('data-section="role"');
  });

  it("puts the role groups above Night Transit's path groups", () => {
    const html = render(roles, "night");
    expect(headings(html).slice(0, 2)).toEqual(["role:Moderators", "role:Crew"]);
    expect(headings(html).at(-1)?.startsWith("offline")).toBe(true);
  });

  it("draws no role group while the roles are not loaded", () => {
    const html = render(null, "lens");
    expect(headings(html)).toEqual(["online:Here now", "offline:Away"]);
    expect(html).not.toContain('data-section="role"');
  });

  it("draws no role group for a hoisted role whose holders are all offline", () => {
    const watchers = {
      ...membersEntry,
      members: membersEntry.members.map((entry) =>
        entry.accountId === SOFIA ? { ...entry, roleIds: [WATCH] } : entry,
      ),
    };
    const html = render(rolesEntry([role(WATCH, "Watchers", { hoist: true })]), "lens", watchers);
    expect(headings(html)).toEqual(["online:Here now", "offline:Away"]);
    expect(html.includes('data-section="role"')).toBe(false);
    // Watchers is still Sofia's role tag among the offline.
    expect(rowOf(html, SOFIA).includes(">Watchers<")).toBe(true);
  });

  it("marks the group's heading with the role's badge", () => {
    const html = render(roles, "lens");
    const head = html.slice(html.indexOf('data-section="role"'), html.indexOf(">Crew<"));
    expect(head).toContain('data-part="head-badge"');
    expect(head).toContain('data-icon="crossed-swords"');
  });
});

describe("a role's colour and badge in the member panel", () => {
  const roles = rolesEntry([MODERATORS, CREW_ROLE]);

  it("draws an online holder's name in the role's colour as it reads in the look, with the badge", () => {
    const html = render(roles, "lens");
    const kenji = rowOf(html, KENJI);
    const color = readableRoleColor(0x3498db, lookFor("lens", "dark"));
    expect(kenji).toContain(`style="color:${color}"`);
    expect(kenji).toContain('data-scope="role-badge"');
    expect(kenji).toContain('data-icon="crossed-swords"');
    expect(kenji).toContain('aria-label="Moderators"');
  });

  it("draws the name of a member with no colour as before", () => {
    const html = render(roles, "lens");
    for (const accountId of [OWNER, LOCAL, MERT, ELIF]) {
      expect(rowOf(html, accountId), prefix(accountId)).not.toContain('style="color');
    }
    expect(rowOf(html, MERT)).not.toContain('data-scope="role-badge"');
  });

  it("keeps an offline holder's name in the row's dimmed colour, its badge still beside it", () => {
    const html = render(roles, "lens");
    const sofia = rowOf(html, SOFIA);
    expect(sofia).toContain('data-presence="offline"');
    expect(sofia).not.toContain('style="color');
    expect(sofia).toContain('data-scope="role-badge"');
  });

  it("draws no colour for a role that was deleted since, and no group", () => {
    const html = render(rolesEntry([CREW_ROLE]), "lens");
    expect(rowOf(html, KENJI)).not.toContain('style="color');
    expect(headings(html)).toEqual(["role:Crew", "online:Here now", "offline:Away"]);
  });

  it("makes the same colour readable in every look", () => {
    for (const experience of EXPERIENCE_IDS) {
      const html = render(roles, experience);
      const color = readableRoleColor(0x3498db, lookFor(experience, "dark"));
      expect(rowOf(html, KENJI), experience).toContain(`style="color:${color}"`);
    }
  });
});
