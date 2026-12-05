import { describe, expect, it } from "vitest";

import { parseYappSetupFields, type YappSetupField } from "../../bridge/yappSetupBridge";
import { webxdcMessages } from "../../i18n/catalogs/en/webxdc";
import { initialSetupDraft, setupLabel, setupProblems, setupValues } from "./yappSetup";

const POLL = [
  { id: "question", type: "text", label: "Question", l10n: { tr: "Soru" }, required: true, maxLength: 300 },
  { id: "options", type: "list", label: "Options", l10n: {}, required: true, minItems: 2, maxItems: 10, maxLength: 120 },
  {
    id: "mode", type: "choice", label: "Answers", l10n: {}, required: true, default: "single",
    options: [
      { id: "single", label: "One answer", l10n: { "pt-BR": "Uma resposta", pt: "Uma" } },
      { id: "multiple", label: "Several answers", l10n: {} },
    ],
  },
];

describe("Yapp setup fields", () => {
  const fields: YappSetupField[] = parseYappSetupFields(POLL);

  it("parses the host's shape and refuses anything else", () => {
    expect(fields.map((field) => field.type)).toEqual(["text", "list", "choice"]);
    expect(() => parseYappSetupFields([{ ...POLL[0], extra: 1 }])).toThrow();
    expect(() => parseYappSetupFields([{ ...POLL[0], type: "color" }])).toThrow();
    expect(() => parseYappSetupFields([{ ...POLL[0], id: "Question" }])).toThrow();
    expect(() => parseYappSetupFields([{ ...POLL[0], maxLength: 5000 }])).toThrow();
    expect(() => parseYappSetupFields([POLL[0], POLL[0]])).toThrow();
    expect(() => parseYappSetupFields([{ ...POLL[2], default: "all" }])).toThrow();
  });

  it("labels by locale, then base language, then as declared", () => {
    expect(setupLabel(fields[0]!, "tr")).toBe("Soru");
    expect(setupLabel(fields[0]!, "de")).toBe("Question");
    const mode = fields[2]!;
    if (mode.type !== "choice") throw new Error("choice");
    expect(setupLabel(mode.options[0]!, "pt-BR")).toBe("Uma resposta");
  });

  it("opens with the defaults and the list minimum", () => {
    expect(initialSetupDraft(fields)).toEqual({ question: "", options: ["", ""], mode: "single" });
  });

  it("sends only when every required value is there and fits", () => {
    const draft = initialSetupDraft(fields);
    expect(setupValues(fields, draft, webxdcMessages)).toBeNull();
    expect(setupValues(fields, { ...draft, question: " Lunch? ", options: ["Pizza", "", " Salad "] }, webxdcMessages))
      .toEqual({ question: "Lunch?", options: ["Pizza", "Salad"], mode: "single" });
    expect(setupValues(fields, { ...draft, question: "Q", options: ["Pizza", ""] }, webxdcMessages)).toBeNull();
  });

  it("names the problems the host would refuse", () => {
    const draft = { question: "x".repeat(301), options: ["a", "a"], mode: "single" };
    const problems = setupProblems(fields, draft, webxdcMessages);
    expect(problems.question).toBe(webxdcMessages.setupTooLong(300));
    expect(problems.options).toBe(webxdcMessages.setupDuplicate);
    expect(setupProblems(fields, { ...draft, question: "Q\u0007" }, webxdcMessages).question).toBe(webxdcMessages.setupControl);
    expect(setupProblems(fields, { ...draft, options: ["a", ""] }, webxdcMessages).options).toBe(webxdcMessages.setupItemsMin(2));
  });

  it("checks numbers against their bounds", () => {
    const [rounds] = parseYappSetupFields([
      { id: "rounds", type: "number", label: "Rounds", l10n: {}, required: false, min: 1, max: 9, integer: true, default: null },
    ]);
    const only = [rounds!];
    expect(setupProblems(only, { rounds: "2.5" }, webxdcMessages).rounds).toBe(webxdcMessages.setupNumberWhole);
    expect(setupProblems(only, { rounds: "12" }, webxdcMessages).rounds).toBe(webxdcMessages.setupNumberRange(1, 9));
    expect(setupValues(only, { rounds: "3" }, webxdcMessages)).toEqual({ rounds: 3 });
    expect(setupValues(only, { rounds: "" }, webxdcMessages)).toEqual({});
  });
});
