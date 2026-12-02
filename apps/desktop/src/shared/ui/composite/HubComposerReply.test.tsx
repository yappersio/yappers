import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, hasPart, parseMarkup, type MarkupNode } from "../../../test/markup";
import { HubComposer, type ComposerContext, type HubComposerProps } from "./HubComposer";

// The composer's additions of test round 1, wave 4: the strip that says "Replying to ..." beside
// the edit strip, and the controls after the input (the emoji button). The keys (Esc closing the
// strip, a suggestion list taking Enter first) are events, covered where the owners are tested.

function props(overrides: Partial<HubComposerProps> = {}): HubComposerProps {
  return {
    value: "",
    onValueChange: () => undefined,
    onSubmit: () => undefined,
    sendState: "idle",
    readOnly: false,
    feedback: null,
    placeholder: "Message #general",
    label: "Message #general",
    labels: {
      send: "Send",
      saveEdit: "Save edit",
      sending: "Sending...",
      sent: "Sent",
      retry: "Retry",
      attach: "Attach files",
    },
    onAttach: () => undefined,
    ...overrides,
  };
}

function part(html: string, name: string): MarkupNode {
  let found: MarkupNode | null = null;
  const visit = (node: MarkupNode) => {
    if (found === null && node.attrs["data-scope"] === "composer" && node.attrs["data-part"] === name) {
      found = node;
    }
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  expect(found, `composer/${name}`).not.toBeNull();
  return found as unknown as MarkupNode;
}

function text(node: MarkupNode): string {
  if (node.tag === "#text") return node.text ?? "";
  return node.children.map(text).join("");
}

const REPLY: ComposerContext = {
  kind: "reply",
  title: "Replying to Aiko Tanaka",
  excerpt: "Meet at the south exit",
  cancelLabel: "Cancel reply",
  onCancel: () => undefined,
};

describe("HubComposer reply strip", () => {
  it("opens the strip with who is answered and the excerpt, and cancels with a button", () => {
    const html = renderToStaticMarkup(<HubComposer {...props({ context: REPLY })} />);
    const strip = part(html, "context");
    expect(strip.attrs["data-state"]).toBe("open");
    expect(strip.attrs["data-kind"]).toBe("reply");
    expect(text(part(html, "context-title"))).toBe("Replying to Aiko Tanaka");
    expect(text(part(html, "context-excerpt"))).toBe("Meet at the south exit");
    expect(byRole(html, "button", "Cancel reply")).not.toBeNull();
    expect(part(html, "root").attrs["data-replying"]).toBe("");
  });

  it("is not an edit: the input and the send box stay as they are", () => {
    const html = renderToStaticMarkup(<HubComposer {...props({ context: REPLY, value: "on my way" })} />);
    const root = part(html, "root");
    expect(root.attrs["data-editing"]).toBeUndefined();
    // An edit turns Send into Save.
    expect(byRole(html, "button", "Save edit")).toBeNull();
    expect(byRole(html, "button", "Send")?.attrs["data-mode"]).toBe("send");
    expect(byRole(html, "textbox", "Message #general")).not.toBeNull();
  });

  it("stays an edit strip for a context without a kind", () => {
    const edit: ComposerContext = { ...REPLY, kind: undefined, title: "Editing message" };
    const html = renderToStaticMarkup(<HubComposer {...props({ context: edit, value: "fixed" })} />);
    expect(part(html, "context").attrs["data-kind"]).toBe("edit");
    expect(part(html, "root").attrs["data-editing"]).toBe("");
    expect(part(html, "root").attrs["data-replying"]).toBeUndefined();
    expect(byRole(html, "button", "Save edit")?.attrs["data-mode"]).toBe("edit");
  });

  it("has no reply mark without a strip", () => {
    const html = renderToStaticMarkup(<HubComposer {...props()} />);
    expect(part(html, "root").attrs["data-replying"]).toBeUndefined();
    expect(part(html, "context").attrs["data-state"]).toBe("closed");
  });
});

describe("HubComposer trailing controls", () => {
  it("puts them between the input and the send box, and marks the bar", () => {
    const html = renderToStaticMarkup(
      <HubComposer {...props({ trailing: <button type="button">Pick an emoji</button> })} />,
    );
    expect(part(html, "bar").attrs["data-trailing"]).toBe("");
    const trailing = part(html, "trailing");
    expect(text(trailing)).toBe("Pick an emoji");
    expect(html.indexOf("<textarea")).toBeLessThan(html.indexOf('data-part="trailing"'));
    expect(html.indexOf('data-part="trailing"')).toBeLessThan(html.indexOf('data-part="send-slot"'));
  });

  it("leaves the bar as it was without them", () => {
    const html = renderToStaticMarkup(<HubComposer {...props()} />);
    expect(part(html, "bar").attrs["data-trailing"]).toBeUndefined();
    expect(hasPart(html, "composer", "trailing")).toBe(false);
  });
});

describe("HubComposer text drops", () => {
  it("marks a writable composer as taking a dropped text, and passes the task to its owner", () => {
    const html = renderToStaticMarkup(<HubComposer {...props({ onDropText: () => undefined })} />);
    expect(html).toContain('data-drop-text=""');
  });

  it("leaves a read-only composer without a drop target", () => {
    const html = renderToStaticMarkup(
      <HubComposer {...props({ readOnly: true, onDropText: () => undefined })} />,
    );
    expect(html).not.toContain("data-drop-text");
  });
});

describe("HubComposer input wiring", () => {
  it("hands the owner's list wiring to the input", () => {
    const html = renderToStaticMarkup(
      <HubComposer
        {...props({
          inputAria: {
            "aria-controls": "mention-list",
            "aria-activedescendant": "mention-list-option-1",
            "aria-autocomplete": "list",
            "aria-haspopup": "listbox",
          },
        })}
      />,
    );
    const input = byRole(html, "textbox", "Message #general");
    expect(input?.attrs["aria-controls"]).toBe("mention-list");
    expect(input?.attrs["aria-activedescendant"]).toBe("mention-list-option-1");
    expect(input?.attrs["aria-autocomplete"]).toBe("list");
    expect(input?.attrs["aria-haspopup"]).toBe("listbox");
  });

  it("adds none of it without a list", () => {
    const input = byRole(renderToStaticMarkup(<HubComposer {...props()} />), "textbox", "Message #general");
    expect(input?.attrs["aria-controls"]).toBeUndefined();
    expect(input?.attrs["aria-activedescendant"]).toBeUndefined();
  });
});
