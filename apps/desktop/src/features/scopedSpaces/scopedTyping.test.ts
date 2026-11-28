import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import type { ScopedAuthorNaming } from "./scopedTimelineAdapter";
import {
  createTypingSender,
  rememberTyperNames,
  shownTypers,
  TYPING_SIGNAL_INTERVAL_MS,
  typingSegments,
  type TyperName,
  type TypingSegment,
} from "./scopedTyping";

const LOCAL = "a".repeat(64);
const MERT = "b".repeat(64);
const DENIZ = "c".repeat(64);
const AIKO = "d".repeat(64);
const STRANGER = "e".repeat(64);

/** Lets every send the sender chained run: each waits on the promise before it. */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 8; turn += 1) await Promise.resolve();
}

function harness(send?: (typing: boolean) => Promise<void>) {
  const calls: boolean[] = [];
  let clock = 1_000;
  const sender = createTypingSender({
    send: (typing) => {
      calls.push(typing);
      return send === undefined ? Promise.resolve() : send(typing);
    },
    now: () => clock,
  });
  return {
    sender,
    calls,
    advance(ms: number) {
      clock += ms;
    },
  };
}

describe("the typing sender", () => {
  it("signals on the first input and then at most every five seconds", async () => {
    const { sender, calls, advance } = harness();
    sender.input("h");
    advance(1_000);
    sender.input("he");
    advance(3_999);
    sender.input("hel");
    await settle();
    expect(calls).toEqual([true]);
    advance(1);
    sender.input("hell");
    await settle();
    expect(calls).toEqual([true, true]);
    advance(TYPING_SIGNAL_INTERVAL_MS - 1);
    sender.input("hello");
    await settle();
    expect(calls).toEqual([true, true]);
    advance(1);
    sender.input("hello!");
    await settle();
    expect(calls).toEqual([true, true, true]);
  });

  it("signals nothing for an empty or blank composer", async () => {
    const { sender, calls } = harness();
    sender.input("");
    sender.input("   \n ");
    await settle();
    expect(calls).toEqual([]);
  });

  it("ends the signal once when the composer is cleared, or the user sends or leaves", async () => {
    const { sender, calls } = harness();
    sender.input("hi");
    sender.input("");
    sender.input("");
    sender.stop();
    await settle();
    expect(calls).toEqual([true, false]);
    // A stop with nothing running says nothing.
    sender.stop();
    await settle();
    expect(calls).toEqual([true, false]);
  });

  it("treats a composer that only holds blanks as cleared", async () => {
    const { sender, calls } = harness();
    sender.input("hi");
    sender.input("  ");
    await settle();
    expect(calls).toEqual([true, false]);
  });

  it("signals again at once after a stop, inside the five seconds", async () => {
    const { sender, calls, advance } = harness();
    sender.input("one");
    advance(500);
    sender.stop();
    advance(500);
    sender.input("two");
    await settle();
    expect(calls).toEqual([true, false, true]);
  });

  it("sends one call at a time, in order, so a stop never overtakes its signal", async () => {
    const releases: (() => void)[] = [];
    const { sender, calls } = harness(
      () =>
        new Promise<void>((resolve) => {
          releases.push(resolve);
        }),
    );
    sender.input("a");
    sender.stop();
    sender.input("b");
    await settle();
    // Only the first is out; the others wait for it.
    expect(calls).toEqual([true]);
    releases.shift()?.();
    await settle();
    expect(calls).toEqual([true, false]);
    releases.shift()?.();
    await settle();
    expect(calls).toEqual([true, false, true]);
  });

  it("ignores input where the user writes no new message, and ends a running signal there", async () => {
    // A channel that turns read-only, or an edit of an old message.
    const { sender, calls, advance } = harness();
    sender.input("a");
    sender.setEnabled(false);
    sender.input("ab");
    advance(TYPING_SIGNAL_INTERVAL_MS);
    sender.input("abc");
    sender.setEnabled(false);
    await settle();
    expect(calls).toEqual([true, false]);
    sender.setEnabled(true);
    sender.input("abcd");
    await settle();
    expect(calls).toEqual([true, false, true]);
  });

  it("goes on after a call that fails, whether it rejects or throws", async () => {
    let failing = true;
    const { sender, calls, advance } = harness(async () => {
      if (failing) throw new Error("no network");
    });
    sender.input("a");
    await settle();
    failing = false;
    advance(TYPING_SIGNAL_INTERVAL_MS);
    sender.input("ab");
    await settle();
    expect(calls).toEqual([true, true]);

    const throwing: boolean[] = [];
    const throwsOnce = createTypingSender({
      send: (typing) => {
        throwing.push(typing);
        if (throwing.length === 1) throw new Error("bad ids");
        return Promise.resolve();
      },
      now: () => 0,
    });
    throwsOnce.input("a");
    throwsOnce.stop();
    await settle();
    expect(throwing).toEqual([true, false]);
  });

  it("repeats the signal at the next input after a send settled, if it types", async () => {
    const { sender, calls, advance } = harness();
    sender.input("second message");
    advance(100);
    sender.input("second message, longer");
    await settle();
    expect(calls).toEqual([true]);
    // The backend ended the signal with the first message's send.
    sender.rearm();
    advance(100);
    sender.input("second message, longer still");
    await settle();
    expect(calls).toEqual([true, true]);

    const idle = harness();
    idle.sender.rearm();
    idle.sender.input("x");
    await settle();
    // One signal: rearming an idle sender does not add a second.
    expect(idle.calls).toEqual([true]);
    idle.advance(100);
    idle.sender.input("xy");
    await settle();
    expect(idle.calls).toEqual([true]);
  });
});

function contact(
  accountId: string,
  state: ContactSnapshot["state"],
  displayName: string | null,
): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: null,
    profile:
      displayName === null
        ? null
        : { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 },
    canAccept: false,
    canIgnore: false,
    canBlock: state !== "blocked",
  };
}

function naming(overrides: Partial<ScopedAuthorNaming> = {}): ScopedAuthorNaming {
  return {
    localAccountId: LOCAL,
    localName: "Caner",
    youLabel: "You",
    contacts: [],
    memberNames: new Map(),
    ...overrides,
  };
}

/** The sentence a line's segments make. */
function typingText(segments: readonly TypingSegment[] | null): string {
  return (segments ?? []).map((segment) => segment.text).join("");
}

describe("who the line names", () => {
  it("names each typer as the channel names its authors, in the order given", () => {
    const named = naming({
      contacts: [contact(MERT, "accepted", "Mert")],
      memberNames: new Map([[DENIZ, "Deniz"]]),
    });
    expect(shownTypers([DENIZ, MERT, STRANGER], named)).toEqual([
      { accountId: DENIZ, name: "Deniz", known: true },
      { accountId: MERT, name: "Mert", known: true },
      { accountId: STRANGER, name: STRANGER.slice(0, 12), known: false },
    ]);
  });

  it("leaves out this account, whichever of its devices types", () => {
    expect(shownTypers([LOCAL, MERT], naming())).toEqual([
      { accountId: MERT, name: MERT.slice(0, 12), known: false },
    ]);
    expect(shownTypers([LOCAL], naming())).toEqual([]);
  });

  it("leaves out the accounts the reader blocks, though the backend's list holds them", () => {
    const named = naming({
      contacts: [contact(MERT, "blocked", "Mert"), contact(DENIZ, "accepted", "Deniz")],
    });
    expect(shownTypers([MERT, DENIZ], named).map((typer) => typer.name)).toEqual(["Deniz"]);
    // Unblocked, the same list shows them again.
    const unblocked = naming({ contacts: [contact(MERT, "accepted", "Mert")] });
    expect(shownTypers([MERT], unblocked).map((typer) => typer.name)).toEqual(["Mert"]);
  });

  it("counts the people it shows, not the list it was given", () => {
    const named = naming({
      contacts: [contact(MERT, "blocked", "Mert")],
      memberNames: new Map([[DENIZ, "Deniz"]]),
    });
    // Four typers, of which this account and one blocked account do not show.
    const typers = shownTypers([LOCAL, MERT, DENIZ, AIKO], named);
    expect(typers).toHaveLength(2);
    expect(typingText(typingSegments(typers, enCatalog.presence.typing))).toBe(
      `Deniz and ${AIKO.slice(0, 12)} are typing\u2026`,
    );
  });
});

describe("the names a line keeps", () => {
  const known = (accountId: string, name: string): TyperName => ({ accountId, name, known: true });
  const unknown = (accountId: string): TyperName => ({
    accountId,
    name: accountId.slice(0, 12),
    known: false,
  });

  it("keeps the name a typer had, once the member left the Space's names mid-sentence", () => {
    const remembered = new Map<string, string>();
    expect(rememberTyperNames([known(MERT, "Mert")], remembered)).toEqual([known(MERT, "Mert")]);
    // The member is gone from the Space's names before the backend takes them off the line.
    expect(rememberTyperNames([unknown(MERT)], remembered)).toEqual([known(MERT, "Mert")]);
  });

  it("names a typer the Space never knew by the id prefix", () => {
    expect(rememberTyperNames([unknown(STRANGER)], new Map())).toEqual([unknown(STRANGER)]);
  });

  it("follows a name that changes while the person types, and forgets who stopped", () => {
    const remembered = new Map<string, string>();
    rememberTyperNames([known(MERT, "Mert"), known(DENIZ, "Deniz")], remembered);
    expect(rememberTyperNames([known(MERT, "Mert K.")], remembered)).toEqual([
      known(MERT, "Mert K."),
    ]);
    expect([...remembered]).toEqual([[MERT, "Mert K."]]);
    // Deniz stopped: a later sentence with an unknown Deniz has nothing to fall back on.
    expect(rememberTyperNames([unknown(DENIZ)], remembered)).toEqual([unknown(DENIZ)]);
  });
});

describe("the typing line's sentence", () => {
  const person = (name: string): TyperName => ({ accountId: name, name, known: true });

  it("says nothing when nobody types", () => {
    expect(typingSegments([], enCatalog.presence.typing)).toBeNull();
  });

  it("names one, two or three typers, and no one for more", () => {
    const words = enCatalog.presence.typing;
    expect(typingText(typingSegments([person("Mert")], words))).toBe("Mert is typing\u2026");
    expect(typingText(typingSegments([person("Mert"), person("Deniz")], words))).toBe(
      "Mert and Deniz are typing\u2026",
    );
    expect(
      typingText(typingSegments([person("Mert"), person("Deniz"), person("Aiko")], words)),
    ).toBe("Mert, Deniz and Aiko are typing\u2026");
    expect(
      typingText(
        typingSegments([person("Mert"), person("Deniz"), person("Aiko"), person("Noah")], words),
      ),
    ).toBe("Several people are typing\u2026");
    const crowd = Array.from({ length: 32 }, (_unused, index) => person(`person ${index}`));
    expect(typingText(typingSegments(crowd, words))).toBe("Several people are typing\u2026");
  });

  it("marks the names, and only the names, to be drawn bold", () => {
    const words = enCatalog.presence.typing;
    expect(typingSegments([person("Mert"), person("Deniz")], words)).toEqual([
      { text: "Mert", name: true },
      { text: " and ", name: false },
      { text: "Deniz", name: true },
      { text: " are typing\u2026", name: false },
    ]);
    expect(typingSegments([person("a"), person("b"), person("c"), person("d")], words)).toEqual([
      { text: "Several people are typing\u2026", name: false },
    ]);
  });

  it("keeps a name that looks like a word of the sentence a name", () => {
    const words = enCatalog.presence.typing;
    const segments = typingSegments([person("and"), person("is")], words) ?? [];
    expect(segments.filter((segment) => segment.name).map((segment) => segment.text)).toEqual([
      "and",
      "is",
    ]);
  });

  it("speaks Turkish with the same shape", () => {
    const words = trCatalog.presence.typing;
    expect(typingText(typingSegments([person("Mert")], words))).toBe(
      "Mert yaz\u0131yor\u2026",
    );
    expect(typingText(typingSegments([person("Mert"), person("Deniz")], words))).toBe(
      "Mert ve Deniz yaz\u0131yor\u2026",
    );
    expect(
      typingText(
        typingSegments([person("Mert"), person("Deniz"), person("Aiko"), person("Noah")], words),
      ),
    ).toBe("Birka\u00e7 ki\u015fi yaz\u0131yor\u2026");
  });
});
