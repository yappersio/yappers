import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import {
  ContextLeading,
  setContextLeadingHost,
  subscribeContextLeadingHost,
  contextLeadingHost,
} from "./contextLeading";

describe("the overlay sheet's leading slot", () => {
  it("is the overlay header's own slot: set while the sheet shows, and announced", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeContextLeadingHost(listener);
    const host = {} as HTMLElement;
    setContextLeadingHost(host);
    expect(contextLeadingHost()).toBe(host);
    setContextLeadingHost(null);
    expect(contextLeadingHost()).toBeNull();
    expect(listener).toHaveBeenCalledTimes(2);
    unsubscribe();
  });

  it("draws nothing without the slot: the docked column's content heads itself", () => {
    expect(renderToStaticMarkup(<ContextLeading><button type="button">Back</button></ContextLeading>))
      .toBe("");
  });
});
