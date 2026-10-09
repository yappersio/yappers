import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { contextDuringMembersExit, resolveScenePanel, SpaceScene, stepChannel, type HeldMembersPresentation, type MembersPresentationIdentity } from "./SpaceScene";
import { landingChannel, rememberChannel } from "./spaceLanding";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { SceneActivity, ScenePresentation } from "./SceneActivity";

const SPACE_ID = "a".repeat(64);

describe("Members exit presentation authority", () => {
  const entry:ScopedQueryEntry={kind:"members",spaceId:SPACE_ID,status:"ready",requestGeneration:1,errorCode:null,members:[]};
  const channels:ScopedQueryEntry={kind:"channels",spaceId:SPACE_ID,status:"ready",requestGeneration:1,errorCode:null,channels:[],categories:[]};
  const identity:MembersPresentationIdentity={accountId:"account-A",spaceId:SPACE_ID,channelId:"channel-A",authority:"same-current-grants",channels,members:entry,roles:null,moderation:null};
  const held:HeldMembersPresentation={identity,context:{title:"Members",node:<p>Committed member rows</p>}};
  it("keeps the same opaque React node only during its inaccessible owned exit", () => {
    const shown=contextDuringMembersExit(null,held,identity,"none",true,false);
    expect(shown.closing).toBe(true);expect(shown.context).toBe(held.context);
    expect(shown.context?.node).toBe(held.context.node);
  });
  it("fresh current content wins on reopen even when the held authority is obsolete", () => {
    const fresh={title:"Fresh Members",node:<p>Current query rows</p>};
    expect(contextDuringMembersExit(fresh,held,{...identity,authority:"new-grants"},"members",true,false)).toEqual({context:fresh,closing:false});
  });
  it("owned finite completion releases the held body", () => {
    expect(contextDuringMembersExit(null,held,identity,"none",false,false)).toEqual({context:null,closing:false});
  });
  it("reduced motion releases immediately", () => {
    expect(contextDuringMembersExit(null,held,identity,"none",true,true)).toEqual({context:null,closing:false});
  });
  it("unknown, departed, inactive or denied current authority fails closed", () => {
    expect(contextDuringMembersExit(null,held,null,"none",true,false)).toEqual({context:null,closing:false});
  });
  it.each(["accountId","spaceId","channelId","authority"] as const)("a changed %s cannot retain prior rows", (key) => {
    expect(contextDuringMembersExit(null,held,{...identity,[key]:"different-current-scope"},"none",true,false)).toEqual({context:null,closing:false});
  });
  it.each(["channels","members","roles","moderation"] as const)("a changed %s snapshot cannot retain stale props", (key) => {
    expect(contextDuringMembersExit(null,held,{...identity,[key]:{...entry,requestGeneration:2}},"none",true,false)).toEqual({context:null,closing:false});
  });
  it.each(["members","settings","channel","search","pins","shared","voice"] as const)("does not substitute held Members for current %s intent", (resolved) => {
    expect(contextDuringMembersExit(null,held,identity,resolved,true,false)).toEqual({context:null,closing:false});
  });
});

describe("scene Activity boundary without the shell", () => {
  it("keeps the shell-free visible fallback accessible and adds no parking owner", () => {
    const html = renderToStaticMarkup(<SceneActivity identity="account:A" active>
      <button type="button">Fallback action</button>
    </SceneActivity>);
    expect(byRole(html, "button", "Fallback action")).not.toBeNull();
    expect(hasPart(html, "space-scene", "parking-owner")).toBe(false);
  });

  it("the first-host sentinel adds no aria hiding or manual React display override", () => {
    const html = renderToStaticMarkup(<ScenePresentation><span>Logical region boundary</span></ScenePresentation>);
    expect(hasPart(html, "space-scene", "activity-sentinel")).toBe(true);
    expect(html).not.toContain("aria-hidden");
    expect(html).not.toContain("display:");
  });
});

function channel(
  channelId: string,
  channelType: ScopedChannelSummary["channelType"],
  unreadCount = 0,
): ScopedChannelSummary {
  return {
    channelId,
    name: channelId,
    mode: "read_write",
    channelType,
    isPrivate: false,
    unreadCount,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
  };
}

describe("resolveScenePanel", () => {
  it("opens members beside a text channel and the voice session beside a voice channel", () => {
    expect(resolveScenePanel({ kind: "auto" }, "text")).toBe("members");
    expect(resolveScenePanel({ kind: "auto" }, "voice")).toBe("voice");
    expect(resolveScenePanel({ kind: "auto" }, null)).toBe("members");
  });

  it("keeps a closed column closed on text, but never hides a voice session", () => {
    expect(resolveScenePanel({ kind: "none" }, "text")).toBe("none");
    expect(resolveScenePanel({ kind: "none" }, "voice")).toBe("voice");
  });

  it("lets the pack decide what stands beside a voice channel", () => {
    expect(resolveScenePanel({ kind: "auto" }, "voice", "session")).toBe("voice");
    expect(resolveScenePanel({ kind: "auto" }, "voice", "space")).toBe("members");
    expect(resolveScenePanel({ kind: "auto" }, "voice", "none")).toBe("none");
    expect(resolveScenePanel({ kind: "none" }, "voice", "space")).toBe("none");
    expect(resolveScenePanel({ kind: "auto" }, "text", "none")).toBe("members");
  });

  it("shows an explicitly opened panel whatever the channel", () => {
    expect(resolveScenePanel({ kind: "settings" }, "voice")).toBe("settings");
    expect(resolveScenePanel({ kind: "channel", channelId: "c" }, "text")).toBe("channel");
    expect(resolveScenePanel({ kind: "search", channelId: "c", previous: { kind: "auto" } }, "text")).toBe("search");
  });

  it("shows a channel's shared content whenever it was asked for (test round 1, T23)", () => {
    expect(resolveScenePanel({ kind: "shared", channelId: "c" }, "text")).toBe("shared");
    expect(resolveScenePanel({ kind: "shared", channelId: "c" }, "voice", "none")).toBe("shared");
  });
});

describe("landingChannel", () => {
  it("lands on the first text channel, never on a voice channel", () => {
    expect(landingChannel(SPACE_ID, [channel("lounge", "voice"), channel("general", "text")])).toBe("general");
  });

  it("lands nowhere in a Space without text channels", () => {
    expect(landingChannel(SPACE_ID, [channel("lounge", "voice")])).toBeNull();
    expect(landingChannel(SPACE_ID, [])).toBeNull();
  });

  it("goes back to the channel the Space last showed, while it still exists", () => {
    const spaceId = "e".repeat(64);
    rememberChannel(spaceId, "photos");
    const channels = [channel("general", "text"), channel("photos", "text")];
    expect(landingChannel(spaceId, channels)).toBe("photos");
    expect(landingChannel(spaceId, [channel("general", "text")])).toBe("general");
  });
});

describe("stepChannel (Alt+Up/Down)", () => {
  const list = [channel("a", "text"), channel("b", "text", 3), channel("c", "voice"), channel("d", "text", 1)];

  it("moves to the next or previous channel, wrapping at the ends", () => {
    expect(stepChannel(list, "a", 1, false)?.channelId).toBe("b");
    expect(stepChannel(list, "a", -1, false)?.channelId).toBe("d");
    expect(stepChannel(list, "d", 1, false)?.channelId).toBe("a");
  });

  it("skips read channels for the unread variants", () => {
    expect(stepChannel(list, "b", 1, true)?.channelId).toBe("d");
    expect(stepChannel(list, "d", 1, true)?.channelId).toBe("b");
  });

  it("starts at the first (Down) or the last (Up) without a current channel", () => {
    expect(stepChannel(list, null, 1, false)?.channelId).toBe("a");
    expect(stepChannel(list, null, -1, false)?.channelId).toBe("d");
  });

  it("finds nothing in a list of one", () => {
    expect(stepChannel([channel("a", "text")], "a", 1, false)).toBeNull();
  });
});

describe("SpaceScene without the shell", () => {
  // The owner and every Admin hold all permissions (the summary states them); a member, its defaults.
  const MEMBER_PERMISSIONS: ScopedPermission[] = ["add_reactions", "join_voice", "send_message", "speak", "view_channel"];

  function render(
    locale: "en" | "tr" = "en",
    standing: { isOwner: boolean; permissions: ScopedPermission[] } = {
      isOwner: true,
      permissions: [...SCOPED_PERMISSIONS],
    },
  ) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
          <SpaceScene
            accountId="acc-1"
            spaceId={SPACE_ID}
            space={{
              spaceId: SPACE_ID,
              name: "Tokyo Crew",
              ownerAccountId: null,
              isOwner: standing.isOwner,
              isMember: true,
              permissions: standing.permissions,
              isAdmin: false,
              channelCount: 0,
              avatar: null,
              archived: false,
              updateRequired: false,
            }}
            code="TKY"
            channelId={null}
            active
            contacts={[]}
            localName={null}
            onSnapshot={() => {}}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
  }

  it("renders its regions inline: the Space's header actions and the loading channel list", () => {
    const html = render();
    expect(hasPart(html, "space-scene", "root")).toBe(true);
    expect(hasPart(html, "space-nav", "actions")).toBe(true);
    expect(byRole(html, "button", "Invite people")).not.toBeNull();
    // Skeletons wait 150 ms (design-system 10.1): the first markup shows the phase only.
    expect(html).not.toContain("Loading channels");
    // Nothing is claimed before the channels answer.
    expect(html).not.toContain("Pick a channel");
  });

  // Test round 1, T29c: the header's invite follows the `invite` permission, not being the owner.
  it("offers the invite to an Admin and to a member whose role grants it, and to no plain member", () => {
    const admin = render("en", { isOwner: false, permissions: [...SCOPED_PERMISSIONS] });
    expect(byRole(admin, "button", "Invite people")).not.toBeNull();
    const inviter = render("en", { isOwner: false, permissions: [...MEMBER_PERMISSIONS, "invite"] });
    expect(byRole(inviter, "button", "Invite people")).not.toBeNull();
    const plain = render("en", { isOwner: false, permissions: MEMBER_PERMISSIONS });
    expect(byRole(plain, "button", "Invite people")).toBeNull();
    // Managing channels or the Space does not invite.
    const managers = render("en", {
      isOwner: false,
      permissions: [...MEMBER_PERMISSIONS, "manage_channels", "manage_space"],
    });
    expect(byRole(managers, "button", "Invite people")).toBeNull();
  });

  it("shows the header's shape while the channel list loads", () => {
    expect(render()).toContain('data-scope="channel-header" data-part="root" data-skeleton=""');
  });

  it("speaks Turkish", () => {
    const html = render("tr");
    expect(byRole(html, "button", "Ki\u015fi davet et")).not.toBeNull();
    expect(byRole(html, "button", "Invite people")).toBeNull();
  });
});
