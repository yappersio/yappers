import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, hasPart } from "../../../test/markup";
import { HubStatusDialog } from "./HubStatusDialog";

function render(props: {
  result?: string | null;
  tip?: boolean;
  content?: boolean;
  stageContent?: boolean;
  closeButton?: boolean;
} = {}): string {
  return renderToStaticMarkup(
    <HubStatusDialog
      open
      portal={false}
      onClose={() => {}}
      title="Hamzalar"
      closeLabel="Close"
      closeButton={props.closeButton}
      step="Getting this Space from a member."
      result={props.result}
      tip={props.tip === true ? { label: "Sync status", children: "Last tried just now" } : undefined}
      content={props.content === true ? <p>What this Space holds</p> : undefined}
      stageContent={props.stageContent === true ? <p>What the words hold</p> : undefined}
      footer={<button type="button">Leave Space</button>}
    />,
  );
}

describe("HubStatusDialog", () => {
  it("keeps one step line under a large animation and the actions at the bottom", () => {
    const html = render();
    expect(byRole(html, "heading", "Hamzalar")).not.toBeNull();
    expect(html).toContain("Getting this Space from a member.");
    expect(hasPart(html, "status", "stage")).toBe(true);
    expect(hasPart(html, "status", "art")).toBe(true);
    expect(byRole(html, "button", "Leave Space")).not.toBeNull();
    expect(html.indexOf('data-part="stage"')).toBeLessThan(html.indexOf('data-part="footer"'));
  });

  it("replaces the animation with the result in the same stage", () => {
    const running = render();
    const finished = render({ result: "The Space arrived." });
    expect(running).toMatch(/data-part="running"/);
    expect(running).not.toMatch(/data-part="running" aria-hidden="true"/);
    expect(finished).toMatch(/data-part="running"[^>]*aria-hidden="true"/);
    expect(finished).toMatch(/data-part="result"[^>]*aria-live="polite"/);
    expect(finished).toContain("The Space arrived.");
    expect(finished).toMatch(/data-part="stage" data-state="result"/);
  });

  it("fills the same fixed stage with content that replaces the animation", () => {
    const html = render({ stageContent: true });
    expect(html).toContain("What the words hold");
    expect(html).toMatch(/data-part="stage" data-state="content"/);
    expect(html).not.toContain('data-part="running"');
  });

  it("keeps the task's own body below the one stage and above the actions", () => {
    const html = render({ content: true });
    expect(html).toContain("What this Space holds");
    expect(html.indexOf('data-part="stage"')).toBeLessThan(html.indexOf("What this Space holds"));
    expect(html.indexOf("What this Space holds")).toBeLessThan(html.indexOf('data-part="footer"'));
  });

  it("offers exactly one (?) for the detail that does not fit the step line", () => {
    expect(render()).not.toContain('data-scope="info-tip"');
    const html = render({ tip: true });
    expect(html.match(/data-scope="info-tip" data-part="trigger"/g)).toHaveLength(1);
    expect(byRole(html, "button", "Sync status")).not.toBeNull();
  });

  it("can omit the close button when there is nothing to cancel", () => {
    expect(byRole(render(), "button", "Close")).not.toBeNull();
    expect(byRole(render({ closeButton: false }), "button", "Close")).toBeNull();
  });
});
