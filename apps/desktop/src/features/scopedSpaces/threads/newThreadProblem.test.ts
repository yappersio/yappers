import { describe, expect, it } from "vitest";

import { newThreadProblem } from "./ScopedNewThreadDialog";

const OK = { title: "Release plan", body: "Let us talk.", tags: [] as number[] };

describe("newThreadProblem", () => {
  it("accepts a titled post with text, and needs no tag unless the forum asks", () => {
    expect(newThreadProblem(OK, false)).toBeNull();
    expect(newThreadProblem({ ...OK, tags: [1] }, true)).toBeNull();
  });

  it("asks for a tag when the forum requires one", () => {
    expect(newThreadProblem(OK, true)).toBe("tag");
  });

  it("bounds the title: not blank, at most 100 characters", () => {
    expect(newThreadProblem({ ...OK, title: "   " }, false)).toBe("title");
    expect(newThreadProblem({ ...OK, title: "x".repeat(100) }, false)).toBeNull();
    expect(newThreadProblem({ ...OK, title: "x".repeat(101) }, false)).toBe("title");
  });

  it("needs text, and reports the title before the text before the tag", () => {
    expect(newThreadProblem({ ...OK, body: " \n " }, false)).toBe("body");
    expect(newThreadProblem({ title: "", body: "", tags: [] }, true)).toBe("title");
    expect(newThreadProblem({ ...OK, body: "" }, true)).toBe("body");
  });
});
