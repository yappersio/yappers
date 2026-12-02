import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedCheckOutgoingText } from "../../bridge/scopedWordFilterBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { ComposerFeedback } from "../../shared/ui/composite/HubComposer";
import { toast } from "../../shared/ui/overlay/toast";
import type { OutgoingVerdict } from "./scopedOutgoingCheck";
import { gateVerdict, useWordFilterGate, type WordFilterGate } from "./useWordFilterGate";

vi.mock("../../bridge/scopedWordFilterBridge", () => ({
  scopedCheckOutgoingText: vi.fn(),
}));
vi.mock("../../shared/ui/overlay/toast", () => ({
  toast: { show: vi.fn() },
}));

const SPACE_ID = "a".repeat(64);

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

beforeEach(() => {
  vi.mocked(scopedCheckOutgoingText).mockReset();
  vi.mocked(toast.show).mockReset();
});

describe("what the composer does with a verdict", () => {
  const en = enCatalog.wordFilter.composer;
  const enReasons = enCatalog.wordFilter.section.reasons;
  const same = () => "hello";

  it("goes on with a text that is clear, or that could not be checked", () => {
    expect(gateVerdict({ kind: "clear" }, "hello", same, en, enReasons)).toEqual({ proceed: true, held: null });
    expect(gateVerdict({ kind: "unchecked" }, "hello", same, en, enReasons)).toEqual({ proceed: true, held: null });
  });

  it("stops a blocked text and names the words that stopped it", () => {
    const result = gateVerdict(
      { kind: "blocked", entries: ["spam", "salak*"], reasons: [] },
      "hello",
      same,
      en,
      enReasons,
    );
    expect(result).toEqual({
      proceed: false,
      blocked: "This Space doesn't allow: spam, salak*. Change the message to send it.",
    });
  });

  it("goes on with a held text and says it waits for a moderator, naming the words", () => {
    const result = gateVerdict({ kind: "held", entries: ["casino"], reasons: [] }, "hello", same, en, enReasons);
    expect(result).toEqual({
      proceed: true,
      held: {
        title: "Waiting for review",
        description: "A moderator has to approve it before others see it. It has: casino.",
      },
    });
  });

  it("stops quietly while an earlier check is out", () => {
    expect(gateVerdict("busy", "hello", same, en, enReasons)).toEqual({ proceed: false, blocked: null });
  });

  it("stops quietly, sending nothing, when the person typed more while the check ran", () => {
    const verdicts: OutgoingVerdict[] = [
      { kind: "clear" },
      { kind: "held", entries: ["casino"], reasons: [] },
      { kind: "blocked", entries: ["spam"], reasons: [] },
    ];
    for (const verdict of verdicts) {
      expect(gateVerdict(verdict, "hello", () => "hello there", en, enReasons)).toEqual({
        proceed: false,
        blocked: null,
      });
    }
  });

  it("speaks Turkish", () => {
    const tr = trCatalog.wordFilter.composer;
    const trReasons = trCatalog.wordFilter.section.reasons;
    expect(gateVerdict({ kind: "blocked", entries: ["salak*"], reasons: [] }, "x", () => "x", tr, trReasons)).toEqual({
      proceed: false,
      blocked:
        "Bu Space \u015funlara izin vermiyor: salak*. G\u00f6ndermek i\u00e7in mesaj\u0131 de\u011fi\u015ftir.",
    });
    const held = gateVerdict({ kind: "held", entries: ["casino"], reasons: [] }, "x", () => "x", tr, trReasons);
    expect(held).toMatchObject({ proceed: true, held: { title: "\u0130ncelemede bekliyor" } });
  });
});

describe("the gate on a Space's composer", () => {
  function mount(
    latest: { current: string },
    setFeedback: (feedback: ComposerFeedback | null) => void = () => undefined,
    locale: "en" | "tr" = "en",
  ): WordFilterGate {
    let gate: WordFilterGate | null = null;
    function Probe() {
      gate = useWordFilterGate(SPACE_ID, latest, setFeedback);
      return null;
    }
    renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <Probe />
      </I18nProvider>,
    );
    if (gate === null) throw new Error("the probe never ran");
    return gate;
  }

  it("sends an empty text on without asking anyone", async () => {
    const gate = mount({ current: "" });
    expect(await gate.passes("", "  ")).toBe(true);
    expect(scopedCheckOutgoingText).not.toHaveBeenCalled();
  });

  it("lets a clear text go, with nothing said", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    const setFeedback = vi.fn();
    const gate = mount({ current: "hello" }, setFeedback);
    expect(await gate.passes("hello", "hello")).toBe(true);
    expect(scopedCheckOutgoingText).toHaveBeenCalledWith(SPACE_ID, "hello", []);
    expect(setFeedback).not.toHaveBeenCalled();
    expect(toast.show).not.toHaveBeenCalled();
  });

  it("asks with the references the send will carry", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    const gate = mount({ current: "@aa hi" }, vi.fn());
    const references = [{ kind: "member" as const, id: "a".repeat(64), start: 0, end: 3 }];
    expect(await gate.passes("@aa hi", "@aa hi", references)).toBe(true);
    expect(scopedCheckOutgoingText).toHaveBeenCalledWith(SPACE_ID, "@aa hi", references);
  });

  it("keeps a blocked text in the composer with the words named", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: ["spam"], held: [], blockedReasons: [], heldReasons: [] });
    const setFeedback = vi.fn();
    const gate = mount({ current: "spam" }, setFeedback);
    expect(await gate.passes("spam", "spam")).toBe(false);
    expect(setFeedback).toHaveBeenCalledWith({
      tone: "danger",
      text: "This Space doesn't allow: spam. Change the message to send it.",
    });
    expect(toast.show).not.toHaveBeenCalled();
  });

  it("lets a held text go and says once that it waits for review", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: [], held: ["casino"], blockedReasons: [], heldReasons: [] });
    const setFeedback = vi.fn();
    const gate = mount({ current: "buy casino" }, setFeedback);
    expect(await gate.passes("buy casino", "buy casino")).toBe(true);
    expect(toast.show).toHaveBeenCalledTimes(1);
    expect(toast.show).toHaveBeenCalledWith({
      tone: "info",
      title: "Waiting for review",
      description: "A moderator has to approve it before others see it. It has: casino.",
    });
    expect(setFeedback).not.toHaveBeenCalled();
  });

  it("lets the text go when the check cannot be made, and says nothing", async () => {
    vi.mocked(scopedCheckOutgoingText).mockRejectedValue({ code: "scoped_network_unavailable" });
    const setFeedback = vi.fn();
    const gate = mount({ current: "hello" }, setFeedback);
    expect(await gate.passes("hello", "hello")).toBe(true);
    expect(setFeedback).not.toHaveBeenCalled();
    expect(toast.show).not.toHaveBeenCalled();
  });

  it("ignores a second Enter while the check is out, and checks and sends the text only once", async () => {
    const answer = deferred<{ blocked: string[]; held: string[]; blockedReasons: []; heldReasons: [] }>();
    vi.mocked(scopedCheckOutgoingText).mockReturnValueOnce(answer.promise);
    const gate = mount({ current: "hello" });

    const first = gate.passes("hello", "hello");
    expect(await gate.passes("hello", "hello")).toBe(false);
    answer.resolve({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });

    expect(await first).toBe(true);
    expect(scopedCheckOutgoingText).toHaveBeenCalledTimes(1);
  });

  it("sends nothing of a text the person kept typing on while it was checked", async () => {
    const answer = deferred<{ blocked: string[]; held: string[]; blockedReasons: []; heldReasons: [] }>();
    vi.mocked(scopedCheckOutgoingText).mockReturnValueOnce(answer.promise);
    const latest = { current: "hello" };
    const setFeedback = vi.fn();
    const gate = mount(latest, setFeedback);

    const pending = gate.passes("hello", "hello");
    latest.current = "hello world";
    answer.resolve({ blocked: ["hello"], held: [], blockedReasons: [], heldReasons: [] });

    // The check was of "hello": it says nothing about "hello world", and nothing is sent yet.
    expect(await pending).toBe(false);
    expect(setFeedback).not.toHaveBeenCalled();
  });

  it("takes the note down when the person types again, and only a note it put up", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: ["spam"], held: [], blockedReasons: [], heldReasons: [] });
    const setFeedback = vi.fn();
    const gate = mount({ current: "spam" }, setFeedback);

    // Typing before any block leaves whatever the composer says alone.
    gate.typed();
    expect(setFeedback).not.toHaveBeenCalled();

    await gate.passes("spam", "spam");
    setFeedback.mockClear();
    gate.typed();
    expect(setFeedback).toHaveBeenCalledTimes(1);
    expect(setFeedback).toHaveBeenCalledWith(null);
    // The next keystroke has nothing left to take down.
    gate.typed();
    expect(setFeedback).toHaveBeenCalledTimes(1);
  });

  it("speaks Turkish when the app does", async () => {
    vi.mocked(scopedCheckOutgoingText).mockResolvedValue({ blocked: ["salak*"], held: [], blockedReasons: [], heldReasons: [] });
    const setFeedback = vi.fn();
    const gate = mount({ current: "salak" }, setFeedback, "tr");
    await gate.passes("salak", "salak");
    expect(setFeedback).toHaveBeenCalledWith({
      tone: "danger",
      text: "Bu Space \u015funlara izin vermiyor: salak*. G\u00f6ndermek i\u00e7in mesaj\u0131 de\u011fi\u015ftir.",
    });
  });
});
