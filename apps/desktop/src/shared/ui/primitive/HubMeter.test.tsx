import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, hasPart } from "../../../test/markup";

import { HubMeter } from "./HubMeter";

describe("HubMeter", () => {
  it("is a meter named by its label, its range following the value", () => {
    const html = renderToStaticMarkup(<HubMeter value={0.7} label="Input level" />);
    const meter = byRole(html, "meter", "Input level");
    expect(meter?.attrs["aria-valuenow"]).toBe("70");
    expect(meter?.attrs["aria-valuemin"]).toBe("0");
    expect(meter?.attrs["aria-valuemax"]).toBe("100");
    expect(html).toContain('data-part="range" style="--p:0.7"');
  });

  it("keeps a value outside 0..1 on the scale", () => {
    expect(renderToStaticMarkup(<HubMeter value={1.6} label="L" />)).toContain("--p:1");
    expect(renderToStaticMarkup(<HubMeter value={-2} label="L" />)).toContain("--p:0");
  });

  it("draws a line across the scale where a threshold is given, and none otherwise", () => {
    const plain = renderToStaticMarkup(<HubMeter value={0.2} label="L" />);
    expect(hasPart(plain, "meter", "threshold")).toBe(false);

    const marked = renderToStaticMarkup(<HubMeter value={0.2} label="L" threshold={0.4} />);
    expect(hasPart(marked, "meter", "threshold")).toBe(true);
    expect(marked).toMatch(/data-part="threshold"[^>]*style="--t:0\.4"/);
    // A line to see, not a second value: it is hidden from assistive technology.
    expect(marked).toMatch(/data-part="threshold"[^>]*aria-hidden="true"/);
  });

  it("keeps a threshold outside 0..1 on the scale", () => {
    expect(renderToStaticMarkup(<HubMeter value={0} label="L" threshold={3} />)).toContain(
      "--t:1",
    );
    expect(renderToStaticMarkup(<HubMeter value={0} label="L" threshold={-1} />)).toContain(
      "--t:0",
    );
  });

  it("says whether the level is past the threshold, only when there is a threshold", () => {
    const past = renderToStaticMarkup(
      <HubMeter value={0.6} label="L" threshold={0.4} passing />,
    );
    expect(past).toContain('data-passing="true"');
    const held = renderToStaticMarkup(
      <HubMeter value={0.1} label="L" threshold={0.4} passing={false} />,
    );
    expect(held).toContain('data-passing="false"');
    const unmarked = renderToStaticMarkup(<HubMeter value={0.6} label="L" passing />);
    expect(unmarked).not.toContain("data-passing");
    const undecided = renderToStaticMarkup(<HubMeter value={0.6} label="L" threshold={0.4} />);
    expect(undecided).not.toContain("data-passing");
  });
});
