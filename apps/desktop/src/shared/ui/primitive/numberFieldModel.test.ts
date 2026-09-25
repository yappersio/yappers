import { describe, expect, it } from "vitest";

import {
  clampNumberFieldValue,
  formatNumberFieldValue,
  initialNumberFieldState,
  isNumberFieldOutOfRange,
  numberFieldDisplayText,
  numberFieldReducer,
  numberFieldRepeatDelayMs,
  parseNumberFieldInput,
  snapNumberFieldValue,
  type NumberFieldConfig,
} from "./numberFieldModel";

const CONFIG: NumberFieldConfig = { min: 0, max: 100, step: 5, decimalSeparator: "." };
const TR_CONFIG: NumberFieldConfig = { ...CONFIG, decimalSeparator: "," };

describe("parseNumberFieldInput", () => {
  const cases: Array<[string, NumberFieldConfig, number | null]> = [
    ["42", CONFIG, 42],
    ["-3.5", CONFIG, -3.5],
    ["", CONFIG, null],
    ["   ", CONFIG, null],
    ["-", CONFIG, null],
    [".", CONFIG, null],
    ["abc", CONFIG, null],
    ["12,5", TR_CONFIG, 12.5],
    ["7", TR_CONFIG, 7],
  ];
  it.each(cases)("parses %j (%o) as %j", (text, config, expected) => {
    expect(parseNumberFieldInput(text, config)).toBe(expected);
  });
});

describe("formatNumberFieldValue", () => {
  it("formats integers without a decimal point", () => {
    expect(formatNumberFieldValue(42, CONFIG)).toBe("42");
  });

  it("uses the locale's decimal separator", () => {
    expect(formatNumberFieldValue(12.5, TR_CONFIG)).toBe("12,5");
  });

  it("prefers a supplied formatter, then still localizes the separator", () => {
    expect(formatNumberFieldValue(12.5, TR_CONFIG, (v) => `${v.toFixed(1)} birim`)).toBe("12,5 birim");
  });
});

describe("clampNumberFieldValue / snapNumberFieldValue", () => {
  it("clamps into [min, max]", () => {
    expect(clampNumberFieldValue(-10, CONFIG)).toBe(0);
    expect(clampNumberFieldValue(500, CONFIG)).toBe(100);
    expect(clampNumberFieldValue(40, CONFIG)).toBe(40);
  });

  it("snaps to the nearest step anchored at min", () => {
    expect(snapNumberFieldValue(7, CONFIG)).toBe(5);
    expect(snapNumberFieldValue(8, CONFIG)).toBe(10);
    const oddMin: NumberFieldConfig = { min: 1, max: 21, step: 5, decimalSeparator: "." };
    expect(snapNumberFieldValue(9, oddMin)).toBe(11); // 1, 6, 11, 16, 21
  });

  it("is a no-op when step is 0", () => {
    const noStep: NumberFieldConfig = { min: 0, max: 100, step: 0, decimalSeparator: "." };
    expect(snapNumberFieldValue(7.3, noStep)).toBe(7.3);
  });
});

describe("isNumberFieldOutOfRange", () => {
  it("flags only values outside [min, max]", () => {
    expect(isNumberFieldOutOfRange(-1, CONFIG)).toBe(true);
    expect(isNumberFieldOutOfRange(101, CONFIG)).toBe(true);
    expect(isNumberFieldOutOfRange(50, CONFIG)).toBe(false);
  });
});

describe("numberFieldReducer", () => {
  it("type: sets the draft without touching the committed value", () => {
    const state = numberFieldReducer(initialNumberFieldState(20), { type: "type", text: "2" }, CONFIG);
    expect(state).toEqual({ value: 20, draft: "2" });
  });

  it("step: Up/Down move by one step, clamped and snapped, and clear the draft", () => {
    const up = numberFieldReducer(initialNumberFieldState(20), { type: "step", direction: 1 }, CONFIG);
    expect(up).toEqual({ value: 25, draft: null });
    const down = numberFieldReducer(initialNumberFieldState(20), { type: "step", direction: -1 }, CONFIG);
    expect(down).toEqual({ value: 15, draft: null });
  });

  it("step: PageUp/PageDown move by 10 steps and clamp at the bounds", () => {
    const state = numberFieldReducer(initialNumberFieldState(90), { type: "step", direction: 1, steps: 10 }, CONFIG);
    expect(state).toEqual({ value: 100, draft: null });
  });

  it("step: steps from the in-progress draft, not the last committed value", () => {
    const editing: import("./numberFieldModel").NumberFieldState = { value: 20, draft: "38" };
    // 38 steps up by 5 -> 43, snapped to the nearest step (anchored at 0) -> 45.
    expect(numberFieldReducer(editing, { type: "step", direction: 1 }, CONFIG)).toEqual({ value: 45, draft: null });
  });

  it("home/end jump to min/max and clear the draft", () => {
    expect(numberFieldReducer(initialNumberFieldState(50), { type: "home" }, CONFIG)).toEqual({
      value: 0,
      draft: null,
    });
    expect(numberFieldReducer(initialNumberFieldState(50), { type: "end" }, CONFIG)).toEqual({
      value: 100,
      draft: null,
    });
  });

  it("commit: parses, clamps and snaps the draft, then clears it", () => {
    const state = numberFieldReducer(
      { value: 20, draft: "238" },
      { type: "commit" },
      CONFIG,
    );
    expect(state).toEqual({ value: 100, draft: null });
  });

  it("commit: an unparsable draft is discarded, keeping the last committed value", () => {
    const state = numberFieldReducer({ value: 20, draft: "abc" }, { type: "commit" }, CONFIG);
    expect(state).toEqual({ value: 20, draft: null });
  });

  it("commit: a no-op when there is no draft", () => {
    const state = initialNumberFieldState(20);
    expect(numberFieldReducer(state, { type: "commit" }, CONFIG)).toBe(state);
  });

  it("revert: discards the draft and keeps the committed value", () => {
    const state = numberFieldReducer({ value: 20, draft: "9999" }, { type: "revert" }, CONFIG);
    expect(state).toEqual({ value: 20, draft: null });
  });
});

describe("numberFieldDisplayText", () => {
  it("shows the draft verbatim while editing", () => {
    expect(numberFieldDisplayText({ value: 20, draft: "2," }, TR_CONFIG)).toBe("2,");
  });

  it("shows the formatted committed value otherwise", () => {
    expect(numberFieldDisplayText({ value: 12.5, draft: null }, TR_CONFIG)).toBe("12,5");
  });
});

describe("numberFieldRepeatDelayMs", () => {
  it("waits 400ms before the first repeat", () => {
    expect(numberFieldRepeatDelayMs(0)).toBe(400);
  });

  it("repeats every 60ms up to the 10th repeat", () => {
    expect(numberFieldRepeatDelayMs(1)).toBe(60);
    expect(numberFieldRepeatDelayMs(9)).toBe(60);
  });

  it("accelerates from the 10th repeat on", () => {
    expect(numberFieldRepeatDelayMs(10)).toBe(20);
    expect(numberFieldRepeatDelayMs(50)).toBe(20);
  });
});

describe("clamp after snapping and step precision (review Y7, Y16)", () => {
  const coarse: NumberFieldConfig = { min: 0, max: 10, step: 4, decimalSeparator: "." };
  const offGrid: NumberFieldConfig = { min: 1, max: 500, step: 5, decimalSeparator: "." };
  const tenths: NumberFieldConfig = { min: 0, max: 1, step: 0.1, decimalSeparator: "." };

  it("stepping up past the last grid point lands on max, never beyond it", () => {
    expect(numberFieldReducer(initialNumberFieldState(8), { type: "step", direction: 1 }, coarse)).toEqual({
      value: 10,
      draft: null,
    });
  });

  it("committing max keeps max even when max is off the step grid", () => {
    expect(numberFieldReducer({ value: 8, draft: "10" }, { type: "commit" }, coarse)).toEqual({ value: 10, draft: null });
    expect(numberFieldReducer({ value: 1, draft: "500" }, { type: "commit" }, offGrid)).toEqual({ value: 500, draft: null });
  });

  it("snapNumberFieldValue clamps its result", () => {
    expect(snapNumberFieldValue(12, coarse)).toBe(10);
    expect(snapNumberFieldValue(-3, coarse)).toBe(0);
  });

  it("three tenths are 0.3, not 0.30000000000000004", () => {
    let state = initialNumberFieldState(0);
    for (let index = 0; index < 3; index++) state = numberFieldReducer(state, { type: "step", direction: 1 }, tenths);
    expect(state.value).toBe(0.3);
  });
});
