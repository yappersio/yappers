import { describe, expect, it } from "vitest";

import type {
  ScopedOnboarding,
  ScopedOnboardingDraft,
  ScopedOnboardingStatus,
} from "../../../bridge/scopedOnboardingBridge";
import {
  acceptAnswers,
  canAdvance,
  canFinish,
  draftOfOnboarding,
  emptyOnboardingDraft,
  emptyQuestion,
  errorAt,
  freshProgress,
  movedItem,
  normalizeOnboardingDraft,
  onboardingGate,
  onboardingSteps,
  roleOfferable,
  sameOnboardingDraft,
  toggleAnswer,
  validateOnboardingDraft,
} from "./onboardingModel";

const ROLE_A = "a".repeat(64);
const ROLE_B = "b".repeat(64);
const ROLE_C = "c".repeat(64);

const CONTENT = {
  welcome: "Welcome!",
  rules: ["Be kind"],
  questions: [
    {
      title: "Race",
      multiple: false,
      required: true,
      options: [
        { label: "Elf", roleIds: [ROLE_B] },
        { label: "Orc", roleIds: [ROLE_A] },
      ],
    },
    {
      title: "Hobbies",
      multiple: true,
      required: false,
      options: [
        { label: "Chess", roleIds: [ROLE_C, ROLE_A] },
        { label: "Art", roleIds: [] },
      ],
    },
  ],
};

function draft(overrides: Partial<ScopedOnboardingDraft> = {}): ScopedOnboardingDraft {
  return { ...emptyOnboardingDraft(), enabled: true, ...overrides };
}

const ALL = new Set([ROLE_A, ROLE_B, ROLE_C]);

describe("the member's flow", () => {
  it("runs welcome, rules, each question and done, skipping what is empty", () => {
    expect(onboardingSteps(CONTENT)).toEqual([
      { kind: "welcome" },
      { kind: "rules" },
      { kind: "question", index: 0 },
      { kind: "question", index: 1 },
      { kind: "done" },
    ]);
    expect(onboardingSteps({ welcome: "  ", rules: [], questions: [] })).toEqual([{ kind: "done" }]);
    expect(onboardingSteps({ welcome: "", rules: ["x"], questions: [] })).toEqual([
      { kind: "rules" },
      { kind: "done" },
    ]);
  });

  it("asks for an agreement to the rules and an answer to a required question", () => {
    const fresh = freshProgress(CONTENT);
    expect(canAdvance({ kind: "welcome" }, CONTENT, fresh)).toBe(true);
    expect(canAdvance({ kind: "rules" }, CONTENT, fresh)).toBe(false);
    expect(canAdvance({ kind: "rules" }, CONTENT, { ...fresh, rulesAgreed: true })).toBe(true);
    expect(canAdvance({ kind: "question", index: 0 }, CONTENT, fresh)).toBe(false);
    expect(canAdvance({ kind: "question", index: 0 }, CONTENT, { ...fresh, answers: [[1], []] })).toBe(true);
    // An optional question may stay empty.
    expect(canAdvance({ kind: "question", index: 1 }, CONTENT, fresh)).toBe(true);
    expect(canAdvance({ kind: "question", index: 9 }, CONTENT, fresh)).toBe(false);
  });

  it("finishes only when every step may be left", () => {
    const fresh = freshProgress(CONTENT);
    expect(canFinish(CONTENT, fresh)).toBe(false);
    expect(canFinish(CONTENT, { rulesAgreed: true, answers: [[0], []] })).toBe(true);
    expect(canFinish(CONTENT, { rulesAgreed: true, answers: [[], []] })).toBe(false);
  });

  it("keeps a single choice to one option and toggles a multiple one", () => {
    expect(toggleAnswer({ multiple: false }, [0], 1)).toEqual([1]);
    expect(toggleAnswer({ multiple: false }, [1], 1)).toEqual([1]);
    expect(toggleAnswer({ multiple: true }, [2], 0)).toEqual([0, 2]);
    expect(toggleAnswer({ multiple: true }, [0, 2], 0)).toEqual([2]);
  });

  it("sends one ascending index list per question, empty where unanswered", () => {
    expect(acceptAnswers(CONTENT, [[0], [1, 0]])).toEqual([[0], [0, 1]]);
    expect(acceptAnswers(CONTENT, [[], [1]])).toEqual([[], [1]]);
    expect(acceptAnswers(CONTENT, [[1]])).toEqual([[1], []]);
  });

  it("gates on a pending status that carries an onboarding", () => {
    const onboarding: ScopedOnboarding = {
      operationId: "1".repeat(64),
      enabled: true,
      requiredVersion: 1,
      appliesFromMs: 0,
      ...CONTENT,
    };
    const status = (over: Partial<ScopedOnboardingStatus>): ScopedOnboardingStatus => ({
      onboarding,
      pending: true,
      acceptedVersion: null,
      canManage: false,
      ...over,
    });
    expect(onboardingGate(status({}))).toBe(onboarding);
    expect(onboardingGate(status({ pending: false }))).toBeNull();
    expect(onboardingGate(status({ onboarding: null }))).toBeNull();
    expect(onboardingGate(null)).toBeNull();
  });
});

describe("offerable roles", () => {
  it("admits a role holding only the member permissions", () => {
    expect(roleOfferable([])).toBe(true);
    expect(roleOfferable(["send_message", "speak", "use_soundboard"])).toBe(true);
    expect(roleOfferable(["send_message", "kick"])).toBe(false);
    expect(roleOfferable(["manage_space"])).toBe(false);
    expect(roleOfferable(["pin_messages"])).toBe(false);
  });
});

describe("the draft", () => {
  it("normalizes: trims, drops empty rules, sorts and dedups roles", () => {
    const normal = normalizeOnboardingDraft(
      draft({
        welcome: "  hi  ",
        rules: [" a ", "   ", "b"],
        questions: [
          {
            title: " T ",
            multiple: false,
            required: true,
            options: [{ label: " L ", roleIds: [ROLE_B, ROLE_A, ROLE_B] }],
          },
        ],
      }),
    );
    expect(normal.welcome).toBe("hi");
    expect(normal.rules).toEqual(["a", "b"]);
    expect(normal.questions[0]).toMatchObject({ title: "T", options: [{ label: "L", roleIds: [ROLE_A, ROLE_B] }] });
  });

  it("accepts a draft at every bound", () => {
    const rules = Array.from({ length: 10 }, () => "r".repeat(300));
    const questions = Array.from({ length: 4 }, (_, q) => ({
      title: "t".repeat(120),
      multiple: true,
      required: false,
      options: Array.from({ length: 8 }, (_, o) => ({
        label: "l".repeat(60),
        roleIds: q * 8 + o < 16 ? [`${(q * 8 + o).toString(16).padStart(2, "0")}`.repeat(32)] : [],
      })),
    }));
    const offerable = new Set(questions.flatMap((q) => q.options.flatMap((o) => o.roleIds)));
    expect(validateOnboardingDraft(draft({ welcome: "w".repeat(1_000), rules, questions }), offerable)).toEqual([]);
  });

  it("counts UTF-8 bytes, not characters", () => {
    // 3 bytes each: 334 characters are 1,002 bytes.
    const euro = String.fromCodePoint(0x20ac);
    const cedilla = String.fromCodePoint(0xe7);
    const errors = validateOnboardingDraft(draft({ welcome: euro.repeat(334) }), ALL);
    expect(errorAt(errors, "welcome")).toBe("welcomeTooLong");
    expect(validateOnboardingDraft(draft({ welcome: euro.repeat(333) }), ALL)).toEqual([]);
    expect(errorAt(validateOnboardingDraft(draft({ rules: [cedilla.repeat(151)] }), ALL), "rules.0")).toBe(
      "ruleTooLong",
    );
  });

  it("names too many rules and keeps a rule's row even when empty rows sit before it", () => {
    expect(
      errorAt(validateOnboardingDraft(draft({ rules: Array.from({ length: 11 }, () => "x") }), ALL), "rules"),
    ).toBe("tooManyRules");
    // Empty rows are dropped on save, so they never count against the bound.
    expect(validateOnboardingDraft(draft({ rules: ["", ...Array.from({ length: 10 }, () => "x")] }), ALL)).toEqual([]);
    const errors = validateOnboardingDraft(draft({ rules: ["", "", "r".repeat(301)] }), ALL);
    expect(errorAt(errors, "rules.2")).toBe("ruleTooLong");
  });

  it("refuses a bad question, option and label", () => {
    const question = { ...emptyQuestion(), title: "", options: [] };
    const errors = validateOnboardingDraft(draft({ questions: [question] }), ALL);
    expect(errorAt(errors, "questions.0.title")).toBe("titleEmpty");
    expect(errorAt(errors, "questions.0.options")).toBe("noOptions");

    const bad = {
      title: "a\nb",
      multiple: false,
      required: true,
      options: [
        { label: "", roleIds: [] },
        { label: "a\nb", roleIds: [] },
        { label: "x".repeat(61), roleIds: [] },
      ],
    };
    const badErrors = validateOnboardingDraft(draft({ questions: [bad] }), ALL);
    expect(errorAt(badErrors, "questions.0.title")).toBe("titleNewline");
    expect(errorAt(badErrors, "questions.0.options.0.label")).toBe("labelEmpty");
    expect(errorAt(badErrors, "questions.0.options.1.label")).toBe("labelNewline");
    expect(errorAt(badErrors, "questions.0.options.2.label")).toBe("labelTooLong");

    const many = {
      ...emptyQuestion(),
      title: "t",
      options: Array.from({ length: 9 }, () => ({ label: "x", roleIds: [] })),
    };
    expect(errorAt(validateOnboardingDraft(draft({ questions: [many] }), ALL), "questions.0.options")).toBe(
      "tooManyOptions",
    );
    const five = Array.from({ length: 5 }, () => ({ ...emptyQuestion(), title: "t", options: [{ label: "x", roleIds: [] }] }));
    expect(errorAt(validateOnboardingDraft(draft({ questions: five }), ALL), "questions")).toBe("tooManyQuestions");
  });

  it("refuses a role that is not offerable and more than 16 distinct roles", () => {
    const one = { ...emptyQuestion(), title: "t", options: [{ label: "x", roleIds: [ROLE_A] }] };
    const errors = validateOnboardingDraft(draft({ questions: [one] }), new Set([ROLE_B]));
    expect(errorAt(errors, "questions.0.options.0.roles")).toBe("roleNotOfferable");

    const ids = Array.from({ length: 17 }, (_, index) => index.toString(16).padStart(2, "0").repeat(32));
    const wide = {
      ...emptyQuestion(),
      title: "t",
      multiple: true,
      options: ids.slice(0, 8).map((id) => ({ label: "x", roleIds: [id] })),
    };
    const wide2 = {
      ...wide,
      options: ids.slice(8, 16).map((id) => ({ label: "x", roleIds: [id] })),
    };
    const wide3 = { ...wide, options: [{ label: "x", roleIds: [ids[16] as string] }] };
    const offerable = new Set(ids);
    expect(validateOnboardingDraft(draft({ questions: [wide, wide2] }), offerable)).toEqual([]);
    expect(errorAt(validateOnboardingDraft(draft({ questions: [wide, wide2, wide3] }), offerable), "roles")).toBe(
      "tooManyRoles",
    );
  });

  it("converts to and from what the Space holds, dropping roles the Space lost", () => {
    const onboarding: ScopedOnboarding = {
      operationId: "1".repeat(64),
      enabled: true,
      requiredVersion: 3,
      appliesFromMs: 1,
      ...CONTENT,
    };
    expect(draftOfOnboarding(null, ALL)).toEqual(emptyOnboardingDraft());
    const back = draftOfOnboarding(onboarding, new Set([ROLE_A]));
    expect(back.enabled).toBe(true);
    expect(back.askEveryoneAgain).toBe(false);
    expect(back.questions[0]?.options.map((option) => option.roleIds)).toEqual([[], [ROLE_A]]);
    expect(sameOnboardingDraft(draftOfOnboarding(onboarding, ALL), draftOfOnboarding(onboarding, ALL))).toBe(true);
    expect(sameOnboardingDraft(back, draftOfOnboarding(onboarding, ALL))).toBe(false);
  });
});

describe("movedItem", () => {
  it("swaps with the neighbour and stops at the edges", () => {
    expect(movedItem(["a", "b", "c"], 1, -1)).toEqual(["b", "a", "c"]);
    expect(movedItem(["a", "b", "c"], 1, 1)).toEqual(["a", "c", "b"]);
    expect(movedItem(["a", "b"], 0, -1)).toEqual(["a", "b"]);
    expect(movedItem(["a", "b"], 1, 1)).toEqual(["a", "b"]);
  });
});
