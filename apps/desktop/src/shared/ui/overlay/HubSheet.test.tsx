import {renderToStaticMarkup} from "react-dom/server";
import {describe, expect, it} from "vitest";
import {byRole} from "../../../test/markup";
import {HubSheet} from "./HubSheet";

describe("retained dock presentation", () => {
  it("default closed dock remains absent", () => {
    expect(renderToStaticMarkup(<HubSheet presentation="docked" open={false} title="Members" onClose={() => {}}>body</HubSheet>)).toBe("");
  });
  it("opt-in closing dock retains its named host but is immediately inert and aria-hidden", () => {
    const html = renderToStaticMarkup(<HubSheet presentation="docked" open={false} retainDocked title="Members" id="context" onClose={() => {}}>body</HubSheet>);
    const node = byRole(html,"complementary","Members");
    expect(node?.attrs.id).toBe("context");
    expect(node?.attrs["data-state"]).toBe("close");
    expect(node?.attrs["aria-hidden"]).toBe("true");
    expect(node?.attrs.inert).toBe("");
    expect(html).toContain("body");
  });
  it("reopened retained dock restores logical accessibility without changing its id/resizer", () => {
    const html = renderToStaticMarkup(<HubSheet presentation="docked" open retainDocked title="Members" id="context" resizable resizeLabel="Resize" onClose={() => {}}>body</HubSheet>);
    const node = byRole(html,"complementary","Members");
    expect(node?.attrs.id).toBe("context");
    expect(node?.attrs["data-state"]).toBe("open");
    expect(node?.attrs.inert).toBeUndefined();
    expect(node?.attrs["aria-hidden"]).toBeUndefined();
    expect(byRole(html,"separator","Resize")?.attrs["aria-valuemin"]).toBe("240");
    expect(byRole(html,"separator","Resize")?.attrs["aria-valuemax"]).toBe("640");
  });
});
