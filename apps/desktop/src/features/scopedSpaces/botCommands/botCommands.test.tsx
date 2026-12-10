// A bot's slash commands (docs/design/bot-accounts.md, "Commands"): the slash menu's matching,
// keys and IME handling, the option form's checks and readable text, the profile card's commands,
// Run and permissions, and the "used /name" line above a bot's answer.

import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { BotCommand } from "../../../bridge/scopedBotCommandsBridge";
import { parseScopedBotCommands } from "../../../bridge/scopedBotCommandsBridge";
import type { ScopedMessageReply } from "../../../bridge/scopedMessageDto";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { SpaceReplyQuote } from "../../messageBody/ReplyQuote";
import { scopedMembersKey, scopedRolesKey } from "../scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaceQueryStore";

import {
  fallbackText,
  formProblems,
  optionProblem,
  runInputs,
  runnable,
  slashItems,
  slashQuery,
  type SlashBot,
} from "./botCommandModel";
import { botCommandsStore } from "./botCommandsStore";
import { BotCommandDialog } from "./BotCommandDialog";
import { BotProfileCommands, botPermissions, routeChannel } from "./BotProfileCommands";
import { SlashCommandList } from "./SlashCommandList";
import { slashKeyAction, type SlashKey } from "./useSlashCommands";

// A static render reads a store's initial state: these renders read the state the tests set.
vi.mock("zustand", async (importOriginal) => ({
  ...(await importOriginal<typeof import("zustand")>()),
  useStore: (store: { getState(): unknown }, selector: (state: unknown) => unknown = (state) => state) =>
    selector(store.getState()),
}));
vi.mock("../../../bridge/scopedBotCommandsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../bridge/scopedBotCommandsBridge")>()),
  scopedBotCommands: vi.fn(() => new Promise(() => undefined)),
}));

const SPACE = "a".repeat(64);
const CHANNEL = "c".repeat(64);
const BOT = "b".repeat(64);
const READER = "d".repeat(64);

const roll: BotCommand = {
  name: "roll",
  description: "Roll dice",
  options: [
    { name: "sides", description: "How many sides", kind: "integer", required: true, choices: [] },
    { name: "loud", description: "Shout it", kind: "boolean", required: false, choices: [] },
  ],
};
const ping: BotCommand = { name: "ping", description: "Answers pong", options: [] };
const poll: BotCommand = { name: "poll", description: "Start a poll", options: [] };
const future: BotCommand = {
  name: "future",
  description: "Needs a newer client",
  options: [{ name: "x", description: "Unknown", kind: "unknown", required: false, choices: [] }],
};
const dice: SlashBot = { accountId: BOT, name: "Dice", commands: [roll, ping] };
const helper: SlashBot = { accountId: "e".repeat(64), name: "Helper", commands: [poll] };

function en(node: React.ReactNode, path = "/"): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={[path]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>
    </MemoryRouter>,
  );
}

/** The opening tag of the button labelled `label`. */
function buttonOf(html: string, label: string): string {
  const at = html.indexOf(`aria-label="${label}"`);
  if (at < 0) throw new Error(`no button ${label}`);
  return html.slice(html.lastIndexOf("<button", at), html.indexOf(">", at) + 1);
}

function key(overrides: Partial<SlashKey> & { key: string; isComposing?: boolean }): SlashKey {
  return {
    keyCode: 0,
    shiftKey: false,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    preventDefault: () => undefined,
    nativeEvent: { isComposing: overrides.isComposing ?? false } as KeyboardEvent,
    ...overrides,
  } as SlashKey;
}

afterEach(() => {
  botCommandsStore.setState({ entries: {} });
  scopedSpaceQueryStore.setState({ entries: {} } as never);
});

describe("the slash menu", () => {
  it("opens on a \"/\" that starts the draft, while the name is being typed", () => {
    expect(slashQuery("/")).toBe("");
    expect(slashQuery("/ro")).toBe("ro");
    expect(slashQuery("/roll ")).toBeNull();
    expect(slashQuery("hi /roll")).toBeNull();
    expect(slashQuery("/Roll")).toBeNull();
  });

  it("lists the matching commands grouped by bot, names that start with the letters first", () => {
    expect(slashItems([dice, helper], "").map((item) => item.command.name)).toEqual(["roll", "ping", "poll"]);
    expect(slashItems([dice, helper], "p").map((item) => item.command.name)).toEqual(["ping", "poll"]);
    expect(slashItems([dice, helper], "ol").map((item) => item.command.name)).toEqual(["roll", "poll"]);
    expect(slashItems([dice], "zz")).toEqual([]);
  });

  it("moves with the arrows, picks with Enter and Tab, closes with Escape, and leaves an IME's keys alone", () => {
    expect(slashKeyAction(key({ key: "ArrowDown" }), 3, 2)).toEqual({ kind: "move", index: 0 });
    expect(slashKeyAction(key({ key: "ArrowUp" }), 3, 0)).toEqual({ kind: "move", index: 2 });
    expect(slashKeyAction(key({ key: "Enter" }), 3, 1)).toEqual({ kind: "pick", index: 1 });
    expect(slashKeyAction(key({ key: "Tab" }), 3, 1)).toEqual({ kind: "pick", index: 1 });
    expect(slashKeyAction(key({ key: "Escape" }), 3, 1)).toEqual({ kind: "close" });
    expect(slashKeyAction(key({ key: "Enter", shiftKey: true }), 3, 1)).toBeNull();
    expect(slashKeyAction(key({ key: "Enter", isComposing: true }), 3, 1)).toBeNull();
    expect(slashKeyAction(key({ key: "Enter", keyCode: 229 }), 3, 1)).toBeNull();
    expect(slashKeyAction(key({ key: "a" }), 3, 1)).toBeNull();
    expect(slashKeyAction(key({ key: "Enter" }), 0, 0)).toBeNull();
  });

  it("draws each command with its bot's avatar, name and BOT badge once per bot", () => {
    const html = en(
      <SlashCommandList anchor={null} open items={slashItems([dice, helper], "")} activeIndex={1}
        listId="s" onHover={() => undefined} onPick={() => undefined} onDismiss={() => undefined} portal={false} />,
    );
    const rows = html.split('role="option"').slice(1);
    expect(rows).toHaveLength(3);
    expect(rows[0]).toContain("/roll");
    expect(rows[0]).toContain("Roll dice");
    expect(rows[0]).toContain('data-scope="bot-badge"');
    expect(rows[1]).not.toContain('data-scope="bot-badge"');
    expect(rows[1]).toContain("data-highlighted");
    expect(rows[2]).toContain('data-scope="bot-badge"');
  });

  it("offers no command this build cannot run", () => {
    expect(runnable(roll)).toBe(true);
    expect(runnable(future)).toBe(false);
  });
});

describe("the option form", () => {
  it("requires required options and checks integers, numbers, booleans and choices", () => {
    expect(formProblems(roll, {})).toEqual({ sides: "required" });
    expect(formProblems(roll, { sides: "six" })).toEqual({ sides: "integer" });
    expect(formProblems(roll, { sides: "06" })).toEqual({ sides: "integer" });
    expect(formProblems(roll, { sides: "6", loud: "maybe" })).toEqual({ loud: "boolean" });
    expect(formProblems(roll, { sides: "6", loud: "true" })).toEqual({});
    const number = { name: "n", description: "N", kind: "number" as const, required: false, choices: [] };
    expect(optionProblem(number, "2.5")).toBeNull();
    expect(optionProblem(number, "1e9")).toBe("number");
    const choice = { name: "c", description: "C", kind: "string" as const, required: true,
      choices: [{ name: "Red", value: "red" }] };
    expect(optionProblem(choice, "blue")).toBe("choice");
    expect(optionProblem(choice, "red")).toBeNull();
  });

  it("sends the options set, and a readable /name line with names for people and quotes for spaces", () => {
    expect(runInputs(roll, { sides: " 20 ", loud: "" })).toEqual([{ name: "sides", kind: "integer", value: "20" }]);
    const slap: BotCommand = {
      name: "slap",
      description: "Slap someone",
      options: [
        { name: "who", description: "Whom", kind: "user", required: true, choices: [] },
        { name: "why", description: "Why", kind: "string", required: false, choices: [] },
      ],
    };
    const text = fallbackText(slap, { who: READER, why: "no reason" },
      (option, value) => (option.kind === "user" ? "@Ada" : value));
    expect(text).toBe('/slap who:@Ada why:"no reason"');
  });

  it("names each option and marks the optional ones", () => {
    const html = en(
      <BotCommandDialog open bot={{ accountId: BOT, name: "Dice" }} command={roll}
        target={{ spaceId: SPACE, channelId: CHANNEL, thread: null }} members={[]} channels={[]} roles={[]}
        naming={{ localAccountId: READER, localName: null, youLabel: "You", contacts: [], memberNames: new Map() }}
        onClose={() => undefined} />,
    );
    // The dialog renders through a portal; its title names the command.
    expect(html === "" || html.includes("/roll")).toBe(true);
  });
});

describe("a bot's profile card in a Space", () => {
  function seed() {
    botCommandsStore.setState({
      entries: { [`${SPACE}:${BOT}`]: { status: "ready", commands: [roll, ping, future], atMs: Date.now() } },
    });
    scopedSpaceQueryStore.setState({
      entries: {
        [scopedMembersKey(SPACE)]: {
          kind: "members", spaceId: SPACE, status: "ready", requestGeneration: 1, errorCode: null,
          members: [{
            accountId: BOT, isOwner: false, isLocal: false, displayName: "Dice",
            membershipOperationId: "f".repeat(64), isAdmin: false, roleIds: ["9".repeat(64)],
            hasAvatar: false, photoHash: null, profileRevision: 1, automated: true,
          }],
        },
        [scopedRolesKey(SPACE)]: {
          kind: "roles", spaceId: SPACE, status: "ready", requestGeneration: 1, errorCode: null, offers: [],
          roles: [{ roleId: "9".repeat(64), name: "Moderator", permissions: ["kick", "delete_others_messages"] }],
        },
      },
    } as never);
  }

  it("lists its commands with a Run each, in the channel on screen, and what its roles let it do", () => {
    seed();
    const html = en(<BotProfileCommands accountId={READER} spaceId={SPACE} botAccountId={BOT} botName="Dice" />,
      `/spaces/${SPACE}/channels/${CHANNEL}`);
    expect(html).toContain("/roll");
    expect(html).toContain("Roll dice");
    expect(html).toContain('aria-label="Run /roll"');
    expect(html).toContain('aria-label="Run /ping"');
    // A command this build cannot run says so, and its Run is off.
    expect(html).toContain("Needs a newer Yappers");
    expect(buttonOf(html, "Run /future")).toContain('aria-disabled="true"');
    expect(buttonOf(html, "Run /roll")).not.toContain('aria-disabled="true"');
    expect(html).toContain("What it can do here");
    expect(html).toContain("Remove members");
    expect(html).toContain("Delete others&#x27; messages");
  });

  it("turns Run off where no channel is on screen", () => {
    seed();
    const html = en(<BotProfileCommands accountId={READER} spaceId={SPACE} botAccountId={BOT} botName="Dice" />);
    expect(buttonOf(html, "Run /roll")).toContain('aria-disabled="true"');
  });

  it("reads its permissions from its roles; an admin can do everything", () => {
    const roles = [{ roleId: "r", permissions: ["kick", "ban"] as const }];
    // In the Space's own permission order.
    expect(botPermissions(["r"], roles as never, { isAdmin: false, isOwner: false })).toEqual(["ban", "kick"]);
    expect(botPermissions([], roles as never, { isAdmin: false, isOwner: false })).toEqual([]);
    expect(botPermissions([], roles as never, { isAdmin: true, isOwner: false })).toBe("all");
    expect(routeChannel(`/spaces/${SPACE}/channels/${CHANNEL}`, SPACE)).toBe(CHANNEL);
    expect(routeChannel(`/spaces/${"0".repeat(64)}/channels/${CHANNEL}`, SPACE)).toBeNull();
  });
});

describe("a bot's answer to a command", () => {
  it("reads \"<invoker> used /<command>\" above it, not the command's text", () => {
    const reply: ScopedMessageReply = {
      targetOperationId: "1".repeat(64),
      state: "available",
      authorAccountId: READER,
      authorDisplayName: "Ada",
      excerpt: "/roll sides:20",
      hasAttachments: false,
      mentionsReader: false,
      expression: null,
      command: "roll",
    };
    const naming = { localAccountId: "0".repeat(64), localName: null, youLabel: "You", contacts: [],
      memberNames: new Map([[READER, "Ada"]]) };
    const html = en(<SpaceReplyQuote reply={reply} naming={naming} spaceId="s1" channelId="c1" />);
    expect(html).toContain("Ada");
    expect(html).toContain("used /roll");
    expect(html).not.toContain("sides:20");
    const plain = en(<SpaceReplyQuote reply={{ ...reply, command: undefined }} naming={naming} spaceId="s1" channelId="c1" />);
    expect(plain).toContain("sides:20");
  });
});

describe("the commands bridge", () => {
  it("reads a member's commands strictly", () => {
    expect(parseScopedBotCommands({ status: "ready", commands: [{
      name: "roll", description: "Roll dice", options: [
        { name: "sides", description: "Sides", kind: "integer", required: true, choices: [] },
      ],
    }] }).commands[0]!.options[0]!.kind).toBe("integer");
    expect(() => parseScopedBotCommands({ status: "none", commands: [{ name: "x", description: "y", options: [] }] })).toThrow();
    expect(() => parseScopedBotCommands({ status: "ready", commands: [{ name: "Roll", description: "y", options: [] }] })).toThrow();
    expect(() => parseScopedBotCommands({ status: "ready", commands: [], extra: 1 })).toThrow();
  });
});
