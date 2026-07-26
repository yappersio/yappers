import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { InspectorFrame } from "./InspectorFrame";
import { UtilityFrame } from "./UtilityFrame";

describe("UtilityFrame", () => {
  it("exposes stable frame variants and slots", () => {
    const markup = renderToStaticMarkup(
      <UtilityFrame
        kind="test-utility"
        presentation="sheet"
        edge="left"
        size="wide"
        header={<span>Header</span>}
        footer={<span>Footer</span>}
      >
        Body
      </UtilityFrame>,
    );

    expect(markup).toContain('data-utility-frame-kind="test-utility"');
    expect(markup).toContain('data-utility-presentation="sheet"');
    expect(markup).toContain('data-utility-edge="left"');
    expect(markup).toContain('data-utility-size="wide"');
    expect(markup).toContain('data-utility-slot="header"');
    expect(markup).toContain('data-utility-slot="body"');
    expect(markup).toContain('data-utility-slot="footer"');
  });
});

describe("InspectorFrame", () => {
  it("provides labelled complementary semantics and compact sheet adaptation", () => {
    const markup = renderToStaticMarkup(
      <InspectorFrame
        id="activity-sidebar"
        kind="network-activity"
        labelledBy="activity-sidebar-title"
        header={<h2 id="activity-sidebar-title">Network activity</h2>}
      >
        Activity
      </InspectorFrame>,
    );

    expect(markup).toContain('role="complementary"');
    expect(markup).toContain(
      'aria-labelledby="activity-sidebar-title"',
    );
    expect(markup).toContain('data-utility-frame-kind="network-activity"');
    expect(markup).toContain('data-utility-presentation="rail"');
    expect(markup).toContain(
      'data-utility-compact-presentation="sheet"',
    );
    expect(markup).toContain('data-utility-edge="right"');
    expect(markup).toContain('data-utility-size="standard"');
  });
});
